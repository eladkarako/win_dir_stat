# Builds the Rust/FLTK port with a static MSVC runtime.
#
# FLTK is compiled from the source bundled in the fltk-sys crate. CMake 3.29
# cannot generate for the installed Visual Studio (18 / 2026), so we force
# Ninja and make sure the MSVC environment (cl.exe, link.exe) is active.
#
# Note: the MSVC environment is set up from a generated .bat file rather than
# `cmd /c "call vcvars && set PATH=...%PATH%"`. In a single cmd command line
# `%PATH%` is expanded before `vcvars64.bat` runs, which would wipe the MSVC
# paths and let GNU coreutils' `link.exe` shadow MSVC's linker.

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Push-Location $root
try {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (-not (Test-Path $vswhere)) {
        throw "vswhere.exe not found. Install Visual Studio with the C++ workload."
    }

    $vsPath = & $vswhere -latest -products * `
        -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 `
        -property installationPath
    if (-not $vsPath) {
        throw "No Visual Studio installation with the C++ toolset was found."
    }

    $vcvars = Join-Path $vsPath "VC\Auxiliary\Build\vcvars64.bat"
    if (-not (Test-Path $vcvars)) {
        throw "vcvars64.bat not found at $vcvars"
    }

    $ninjaDir = "C:\Program Files\Python312\Scripts"
    if (-not (Test-Path (Join-Path $ninjaDir "ninja.exe"))) {
        $ninjaDir = ""
    }

    $bat = Join-Path $root "build-env.bat"
    $lines = @(
        "@echo off",
        "call `"$vcvars`" >nul",
        "if errorlevel 1 exit /b 1"
    )
    if ($ninjaDir) {
        $lines += "set `"PATH=$ninjaDir;%PATH%`""
    }
    $lines += "set CMAKE_GENERATOR=Ninja"
    $lines += "cargo build --release"

    Set-Content -Path $bat -Value $lines -Encoding ASCII
    try {
        Write-Host "Building windirstat-rs (release, static CRT)..."
        cmd.exe /c "`"$bat`""
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    }
    finally {
        Remove-Item $bat -ErrorAction SilentlyContinue
    }

    Write-Host ""
    Write-Host "Built: $root\target\x86_64-pc-windows-msvc\release\windirstat-rs.exe"
}
finally {
    Pop-Location
}
