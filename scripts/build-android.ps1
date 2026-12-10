param(
    [switch]$Release,
    [switch]$IncludeX86_64
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    if (-not $env:JAVA_HOME -or -not (Test-Path (Join-Path $env:JAVA_HOME "bin\java.exe"))) {
        $zulu21 = "C:\Program Files\Zulu\zulu-21"
        if (Test-Path $zulu21) {
            $env:JAVA_HOME = $zulu21
        }
    }

    $ndkArgs = @("ndk", "-t", "arm64-v8a")
    if ($IncludeX86_64) {
        $ndkArgs += @("-t", "x86_64")
    }
    $ndkArgs += @("-P", "34", "-o", "app/src/main/jniLibs", "build", "--lib", "-p", "busic-app")
    if ($Release) {
        $ndkArgs += "--release"
    }

    Write-Host ">> Building Rust native library: cargo $($ndkArgs -join ' ')"
    & cargo @ndkArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $gradleTask = if ($Release) { ":app:assembleRelease" } else { ":app:assembleDebug" }
    $gradleArgs = @($gradleTask, "-PskipRustBuild=true")
    if ($IncludeX86_64) {
        $gradleArgs += "-PincludeX86_64=true"
    }

    Write-Host ">> Packaging Android APK: .\gradlew.bat $($gradleArgs -join ' ')"
    & .\gradlew.bat @gradleArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
