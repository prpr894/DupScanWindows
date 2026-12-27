# Run this from a Windows desktop with WebView2. All sample input and test app data stay in .sandbox_testdata.
$ErrorActionPreference = 'Stop'
Push-Location (Resolve-Path "$PSScriptRoot/..")
try {
    if (Test-Path -LiteralPath ".tools/cargo/bin/cargo.exe") { . ./scripts/env.ps1 }
    $env:TEMP = Join-Path (Get-Location).Path '.sandbox_testdata/tmp'
    $env:TMP = $env:TEMP
    New-Item -ItemType Directory -Force $env:TEMP | Out-Null
    python .sandbox_testdata/generate.py all
    if ($LASTEXITCODE) { throw 'Fixture generation failed' }
    if (-not (Test-Path -LiteralPath ".sandbox_testdata/bin/ffmpeg.exe")) {
        throw 'Use scripts/bootstrap.ps1 for the optional FFmpeg test binary.'
    }
    Push-Location src-tauri
    try {
        cargo fmt --check
        if ($LASTEXITCODE) { throw 'Rust formatting check failed' }
        cargo check --locked
        if ($LASTEXITCODE) { throw 'Rust check failed' }
        cargo clippy --locked --all-targets -- -D warnings
        if ($LASTEXITCODE) { throw 'Rust lints failed' }
        cargo test --locked -- --nocapture
        if ($LASTEXITCODE) { throw 'Rust tests failed' }
    } finally { Pop-Location }
    npm run typecheck
    if ($LASTEXITCODE) { throw 'TypeScript check failed' }
    npm test
    if ($LASTEXITCODE) { throw 'Frontend tests failed' }
    npm run build
    if ($LASTEXITCODE) { throw 'Vite build failed' }
    & ./scripts/test-archive-ui.ps1
    npm run tauri -- build
    if ($LASTEXITCODE) { throw 'Desktop build failed' }
    npm run test:desktop
    if ($LASTEXITCODE) { throw 'Desktop acceptance failed' }
    & ./scripts/package-check.ps1
    & ./.sandbox_testdata/benchmark.ps1
    node .sandbox_testdata/performance.mjs
    if ($LASTEXITCODE) { throw 'Desktop benchmark failed' }
    Write-Output 'DupScan acceptance passed.'
} finally { Pop-Location }
