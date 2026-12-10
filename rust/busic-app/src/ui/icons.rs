use std::sync::OnceLock;

use egui::epaint::Vertex;
use egui::{
    Color32, ColorImage, Context, Id, Mesh, Painter, Pos2, Rect, Shape, TextureHandle,
    TextureOptions, pos2, vec2,
};

use super::iconpark_svg::{ALL_ICONS, icon_index, icon_svg};

/// Official ByteDance IconPark (Apache-2.0) vector icons, rasterized lazily once via `resvg`
/// into a supersampled GPU alpha-mask atlas for sub-pixel anti-aliased rendering at any size,
/// color, opacity, or arbitrary rotation angle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Next,
    Prev,
    Search,
    Settings,
    Back,
    ChevronRight,
    ChevronDown,
    HeartFilled,
    HeartOutline,
    MusicNote,
    Folder,
    Disc,
    Cloud,
    Clock,
    Queue,
    MoreDots,
    Plus,
    Close,
    Refresh,
    Shuffle,
    RepeatAll,
    RepeatOne,
    Sliders,
    Home,
    HomeFilled,
    Person,
    PersonFilled,
    Check,
    Copy,
    Trash,
    Sparkles,
    Lyrics,
    Palette,
    Globe,
    Info,
    Headphones,
}

const ATLAS_COLS: usize = 8;
const ATLAS_ROWS: usize = 5;
const CELL_PX: usize = 128;
const PAD_PX: usize = 4;
const DRAW_PX: usize = CELL_PX - PAD_PX * 2; // 120px = 2.5x supersampling of 48x48 IconPark grid
const ATLAS_W: usize = ATLAS_COLS * CELL_PX;
const ATLAS_H: usize = ATLAS_ROWS * CELL_PX;

static ATLAS_IMAGE: OnceLock<ColorImage> = OnceLock::new();

fn build_iconpark_atlas_image() -> ColorImage {
    let mut atlas = vec![0u8; ATLAS_W * ATLAS_H * 4];
    let opts = resvg::usvg::Options::default();

    for (idx, &icon) in ALL_ICONS.iter().enumerate() {
        let svg_str = icon_svg(icon);
        let Ok(tree) = resvg::usvg::Tree::from_str(svg_str, &opts) else {
            log::error!("Failed to parse IconPark SVG for {icon:?}");
            continue;
        };
        let Some(mut pixmap) = resvg::tiny_skia::Pixmap::new(DRAW_PX as u32, DRAW_PX as u32) else {
            continue;
        };
        let sx = DRAW_PX as f32 / tree.size().width().max(1.0);
        let sy = DRAW_PX as f32 / tree.size().height().max(1.0);
        resvg::render(
            &tree,
            resvg::tiny_skia::Transform::from_scale(sx, sy),
            &mut pixmap.as_mut(),
        );

        let col = idx % ATLAS_COLS;
        let row = idx / ATLAS_COLS;
        let dst_x0 = col * CELL_PX + PAD_PX;
        let dst_y0 = row * CELL_PX + PAD_PX;
        let src = pixmap.data();

        for y in 0..DRAW_PX {
            let src_row = y * DRAW_PX * 4;
            let dst_row = ((dst_y0 + y) * ATLAS_W + dst_x0) * 4;
            atlas[dst_row..dst_row + DRAW_PX * 4]
                .copy_from_slice(&src[src_row..src_row + DRAW_PX * 4]);
        }
    }

    ColorImage::from_rgba_premultiplied([ATLAS_W, ATLAS_H], &atlas)
}

fn atlas_texture(ctx: &Context) -> TextureHandle {
    let id = Id::unique("busic_iconpark_atlas_v1");
    if let Some(tex) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return tex;
    }
    let image = ATLAS_IMAGE.get_or_init(build_iconpark_atlas_image).clone();
    let tex = ctx.load_texture("busic_iconpark_atlas", image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

#[inline]
fn icon_uv_rect(icon: Icon) -> Rect {
    let idx = icon_index(icon);
    let col = idx % ATLAS_COLS;
    let row = idx / ATLAS_COLS;
    let x0 = (col * CELL_PX + PAD_PX) as f32 / ATLAS_W as f32;
    let y0 = (row * CELL_PX + PAD_PX) as f32 / ATLAS_H as f32;
    let x1 = (col * CELL_PX + PAD_PX + DRAW_PX) as f32 / ATLAS_W as f32;
    let y1 = (row * CELL_PX + PAD_PX + DRAW_PX) as f32 / ATLAS_H as f32;
    Rect::from_min_max(pos2(x0, y0), pos2(x1, y1))
}

/// Renders an official ByteDance IconPark vector icon centered at `center` with optical size `size`
/// and tinted cleanly by `color` (preserving full anti-aliasing even at partial opacity).
pub fn paint_icon(painter: &Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    if size <= 0.5 || color.a() == 0 {
        return;
    }
    let tex = atlas_texture(painter.ctx());
    let rect = Rect::from_center_size(center, vec2(size, size));
    let uv = icon_uv_rect(icon);
    painter.image(tex.id(), rect, uv, color);
}

/// Renders any ByteDance IconPark icon rotated smoothly by `angle_rad` around `center`
/// in a single GPU textured quad draw call.
pub fn paint_icon_rotated(
    painter: &Painter,
    center: Pos2,
    size: f32,
    icon: Icon,
    angle_rad: f32,
    color: Color32,
) {
    if size <= 0.5 || color.a() == 0 {
        return;
    }
    if angle_rad.abs() < 1e-4 {
        paint_icon(painter, center, size, icon, color);
        return;
    }

    let tex = atlas_texture(painter.ctx());
    let uv = icon_uv_rect(icon);
    let half = size * 0.5;
    let (sin_a, cos_a) = angle_rad.sin_cos();

    let rot = |dx: f32, dy: f32| -> Pos2 {
        pos2(
            center.x + dx * cos_a - dy * sin_a,
            center.y + dx * sin_a + dy * cos_a,
        )
    };

    let mut mesh = Mesh::with_texture(tex.id());
    mesh.vertices.push(Vertex {
        pos: rot(-half, -half),
        uv: uv.left_top(),
        color,
    });
    mesh.vertices.push(Vertex {
        pos: rot(half, -half),
        uv: uv.right_top(),
        color,
    });
    mesh.vertices.push(Vertex {
        pos: rot(half, half),
        uv: uv.right_bottom(),
        color,
    });
    mesh.vertices.push(Vertex {
        pos: rot(-half, half),
        uv: uv.left_bottom(),
        color,
    });
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_iconpark_svgs_parse_and_rasterize_cleanly() {
        assert_eq!(ALL_ICONS.len(), super::super::iconpark_svg::ICON_COUNT);
        let img = build_iconpark_atlas_image();
        assert_eq!(img.resolution(), [ATLAS_W, ATLAS_H]);

        for (idx, &icon) in ALL_ICONS.iter().enumerate() {
            assert_eq!(icon_index(icon), idx);
            let col = idx % ATLAS_COLS;
            let row = idx / ATLAS_COLS;
            let x0 = col * CELL_PX + PAD_PX;
            let y0 = row * CELL_PX + PAD_PX;

            let mut opaque_px = 0usize;
            for y in y0..(y0 + DRAW_PX) {
                for x in x0..(x0 + DRAW_PX) {
                    if img.pixels()[y * ATLAS_W + x].a() > 20 {
                        opaque_px += 1;
                    }
                }
            }
            assert!(
                opaque_px > 40,
                "IconPark icon {icon:?} rasterized empty ({opaque_px} pixels)"
            );
        }

        // Verify paint_icon & paint_icon_rotated produce valid shapes without panicking
        let ctx = Context::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for &icon in &ALL_ICONS {
                paint_icon(ui.painter(), pos2(32.0, 32.0), 24.0, icon, Color32::WHITE);
            }
            paint_icon_rotated(
                ui.painter(),
                pos2(64.0, 64.0),
                24.0,
                Icon::Settings,
                0.75,
                Color32::WHITE,
            );
        });
        out.textures_delta.clear();
        assert!(!out.shapes.is_empty());
    }
}
