# Optional project-only toolchain for machines without Rust on PATH.
$ErrorActionPreference = 'Stop'
Push-Location (Resolve-Path "$PSScriptRoot/..")
try {
    . ./scripts/env.ps1
    New-Item -ItemType Directory -Force .tools | Out-Null
    if (-not (Test-Path "$env:CARGO_HOME/bin/rustup.exe")) {
        $url = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
        Invoke-WebRequest -Uri "$url.sha256" -OutFile .tools/rustup.sha256
        Invoke-WebRequest -Uri $url -OutFile .tools/rustup-init.exe
        $expected = (Get-Content -LiteralPath .tools/rustup.sha256 -Raw).Trim().Split(' ')[0]
        if ((Get-FileHash .tools/rustup-init.exe -Algorithm SHA256).Hash -ne $expected) {
            throw 'rustup-init SHA256 verification failed'
        }
        & ./.tools/rustup-init.exe -y --no-modify-path --profile minimal --default-host x86_64-pc-windows-msvc --default-toolchain stable
        if ($LASTEXITCODE) { throw 'Rust installation failed' }
    }
    rustup component add rustfmt clippy
    if ($LASTEXITCODE) { throw 'Rust components unavailable' }
    npm ci --no-audit --no-fund
    if ($LASTEXITCODE) { throw 'npm ci failed' }
    python -c "import PIL, imageio_ffmpeg"
    if ($LASTEXITCODE) {
        python -m pip install --disable-pip-version-check --no-cache-dir --target .tools/python -r scripts/requirements-test.txt
        if ($LASTEXITCODE) { throw 'Python fixture tools unavailable' }
    }
    rustc --version
    cargo --version
    node --version
    python --version
    Write-Output 'Project toolchain ready. In a fresh PowerShell run: . ./scripts/env.ps1'
} finally { Pop-Location }
