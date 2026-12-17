use std::borrow::Cow;
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue};
use ort::value::{TensorElementType, TensorRef, ValueType};

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

pub(crate) fn ort_environment() -> Result<&'static Environment, String> {
    let res = ORT_ENV.get_or_init(|| {
        // Resolve the ONNX Runtime dynamic library path cleanly per platform.
        let candidates: Vec<String> = {
            let mut list = Vec::new();
            if let Ok(path) = std::env::var("ORT_DYLIB_PATH") {
                if !path.trim().is_empty() {
                    list.push(path);
                }
            }
            #[cfg(target_os = "android")]
            {
                list.push("libonnxruntime.so".to_string());
            }
            #[cfg(target_os = "windows")]
            {
                list.push("onnxruntime.dll".to_string());
            }
            #[cfg(all(unix, not(target_os = "android"), not(target_os = "macos")))]
            {
                list.push("libonnxruntime.so".to_string());
            }
            #[cfg(target_os = "macos")]
            {
                list.push("libonnxruntime.dylib".to_string());
            }
            list
        };

        let mut last_err = String::from("No ONNX Runtime library path candidates");
        for path in &candidates {
            match ort::init_from(path) {
                Ok(builder) => match builder.with_name("busic-breeze").build() {
                    Ok(env) => return Ok(env),
                    Err(e) => last_err = format!("ORT env init failed for {path}: {e}"),
                },
                Err(e) => last_err = format!("Failed to load ORT library {path}: {e}"),
            }
        }
        Err(last_err)
    });

    match res {
        Ok(env) => Ok(env),
        Err(err) => Err(err.clone()),
    }
}

struct RecurrentState {
    input_name: String,
    output_name: String,
    shape: Vec<usize>,
    data: Vec<f32>,
}

/// Real-time Breeze (FourStem) ONNX session with 28 recurrent state tensors.
pub struct BreezeModel {
    session: Session,
    pub spectrum: Vec<f32>,
    pub stems: Vec<f32>,
    states: Vec<RecurrentState>,
}

impl BreezeModel {
    const SPECTRUM_SHAPE: [usize; 4] = [1, 8, 4, 1024];
    const STEMS_SHAPE: [usize; 4] = [1, 8, 16, 1024];

    pub fn from_bytes(model_bytes: &[u8]) -> Result<Self, String> {
        let env = ort_environment()?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(1, 3);

        let mut builder = Session::builder(env)
            .map_err(|e| format!("Session::builder failed: {e}"))?
            .with_intra_threads(threads)
            .unwrap_or_else(|e| e.recover())
            .with_inter_threads(1)
            .unwrap_or_else(|e| e.recover())
            .with_optimization_level(GraphOptimizationLevel::All)
            .unwrap_or_else(|e| e.recover())
            .with_config_entry("session.intra_op.allow_spinning", "0")
            .unwrap_or_else(|e| e.recover());

        let session = builder
            .commit_from_memory(model_bytes)
            .map_err(|e| format!("Failed to load Breeze ONNX model: {e}"))?;

        if session.inputs().len() != 29 || session.outputs().len() != 29 {
            return Err(format!(
                "Unexpected Breeze IO count: inputs={}, outputs={}",
                session.inputs().len(),
                session.outputs().len()
            ));
        }

        let input_shape = |name: &str| -> Result<Vec<usize>, String> {
            let outlet = session
                .inputs()
                .iter()
                .find(|o| o.name() == name)
                .ok_or_else(|| format!("Missing input tensor {name}"))?;
            extract_float_shape(outlet.dtype(), name)
        };
        let output_shape = |name: &str| -> Result<Vec<usize>, String> {
            let outlet = session
                .outputs()
                .iter()
                .find(|o| o.name() == name)
                .ok_or_else(|| format!("Missing output tensor {name}"))?;
            extract_float_shape(outlet.dtype(), name)
        };

        let spec_shape = input_shape("input_1")?;
        let stem_shape = output_shape("Identity")?;
        if spec_shape != Self::SPECTRUM_SHAPE {
            return Err(format!("Unexpected input_1 shape: {spec_shape:?}"));
        }
        if stem_shape != Self::STEMS_SHAPE {
            return Err(format!("Unexpected Identity shape: {stem_shape:?}"));
        }

        let mut states = Vec::with_capacity(28);
        for index in 1..=28 {
            let in_name = format!("input_{}", index + 1);
            let out_name = format!("Identity_{index}");
            let shape = input_shape(&in_name)?;
            let out_s = output_shape(&out_name)?;
            if shape != out_s {
                return Err(format!(
                    "State shape mismatch for {in_name} ({shape:?}) vs {out_name} ({out_s:?})"
                ));
            }
            let numel: usize = shape
                .iter()
                .try_fold(1usize, |acc, &d| acc.checked_mul(d))
                .ok_or_else(|| format!("Tensor element count overflow for {in_name}"))?;
            states.push(RecurrentState {
                input_name: in_name,
                output_name: out_name,
                shape,
                data: vec![0.0f32; numel],
            });
        }

        Ok(Self {
            session,
            spectrum: vec![0.0f32; Self::SPECTRUM_SHAPE.iter().product()],
            stems: vec![0.0f32; Self::STEMS_SHAPE.iter().product()],
            states,
        })
    }

    pub fn reset(&mut self) {
        for state in &mut self.states {
            state.data.fill(0.0);
        }
    }

    pub fn run(&mut self) -> Result<(), String> {
        let mut feed: Vec<(Cow<'_, str>, SessionInputValue<'_>)> = Vec::with_capacity(29);
        let spec_tensor =
            TensorRef::from_array_view((Self::SPECTRUM_SHAPE.as_slice(), self.spectrum.as_slice()))
                .map_err(|e| format!("Failed to create input_1 tensor view: {e}"))?;
        feed.push((
            Cow::Borrowed("input_1"),
            SessionInputValue::from(spec_tensor),
        ));

        for state in &self.states {
            let tensor =
                TensorRef::from_array_view((state.shape.as_slice(), state.data.as_slice()))
                    .map_err(|e| {
                        format!("Failed to create {} tensor view: {e}", state.input_name)
                    })?;
            feed.push((
                Cow::Borrowed(state.input_name.as_str()),
                SessionInputValue::from(tensor),
            ));
        }

        let outputs = self
            .session
            .run(feed)
            .map_err(|e| format!("Breeze ONNX inference failed: {e}"))?;

        let stems_val = outputs
            .get("Identity")
            .ok_or_else(|| "Missing Identity output tensor".to_string())?;
        let (_, stems_slice) = stems_val
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Failed to extract Identity tensor: {e}"))?;
        if stems_slice.len() != self.stems.len() {
            return Err(format!(
                "Identity output length mismatch: {} vs {}",
                stems_slice.len(),
                self.stems.len()
            ));
        }
        self.stems.copy_from_slice(stems_slice);

        // Copy recurrent output states into next step's input buffers.
        let mut next_states: Vec<Vec<f32>> = Vec::with_capacity(self.states.len());
        for state in &self.states {
            let out_val = outputs
                .get(state.output_name.as_str())
                .ok_or_else(|| format!("Missing output tensor {}", state.output_name))?;
            let (_, out_slice) = out_val
                .try_extract_tensor::<f32>()
                .map_err(|e| format!("Failed to extract {}: {e}", state.output_name))?;
            if out_slice.len() != state.data.len() {
                return Err(format!(
                    "Recurrent state length mismatch for {}: {} vs {}",
                    state.output_name,
                    out_slice.len(),
                    state.data.len()
                ));
            }
            next_states.push(out_slice.to_vec());
        }
        drop(outputs);

        for (state, next) in self.states.iter_mut().zip(next_states) {
            state.data.copy_from_slice(&next);
        }
        Ok(())
    }
}

fn extract_float_shape(dtype: &ValueType, name: &str) -> Result<Vec<usize>, String> {
    match dtype {
        ValueType::Tensor { ty, shape, .. } => {
            if *ty != TensorElementType::Float32 {
                return Err(format!("Expected Float32 for {name}, got {ty:?}"));
            }
            let mut dims = Vec::with_capacity(shape.len());
            for &dim in shape.iter() {
                if dim <= 0 {
                    return Err(format!("Non-positive dimension {dim} in {name}"));
                }
                dims.push(dim as usize);
            }
            Ok(dims)
        }
        other => Err(format!("Expected Tensor for {name}, got {other:?}")),
    }
}
