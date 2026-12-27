# Only this isolated build substitutes the native file picker. The actual
# commands, archive files, scan engine and user interface run unchanged.
$ErrorActionPreference = 'Stop'
Push-Location (Resolve-Path "$PSScriptRoot/..")
$oldTarget = $env:CARGO_TARGET_DIR
$oldDebug = $env:CARGO_PROFILE_DEV_DEBUG
$oldPackage = $env:DUPSCAN_TEST_PACKAGE
try {
    if (Test-Path -LiteralPath ".tools/cargo/bin/cargo.exe") { . ./scripts/env.ps1 }
    $sandbox = Get-Item -LiteralPath '.sandbox_testdata'
    if ($sandbox.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected sandbox link' }
    $id = [Guid]::NewGuid().ToString('N')
    $tree = Join-Path $sandbox.FullName "archive-ui-$id"
    $output = Join-Path $sandbox.FullName "package-$id"
    New-Item -ItemType Directory -Path $tree,"$tree/src-tauri",$output | Out-Null
    Copy-Item -LiteralPath src,public,index.html,vite.config.ts,package.json,package-lock.json,tsconfig.json -Destination $tree -Recurse
    Copy-Item -LiteralPath src-tauri/src,src-tauri/icons,src-tauri/capabilities,src-tauri/Cargo.lock,src-tauri/Cargo.toml,src-tauri/build.rs,src-tauri/tauri.conf.json -Destination "$tree/src-tauri" -Recurse
    $env:CARGO_TARGET_DIR = Join-Path $sandbox.FullName 'archive-ui-target'
    $env:CARGO_PROFILE_DEV_DEBUG = '0'
    Push-Location $tree
    try {
        Add-Content -LiteralPath src/bridge.ts -Encoding utf8 -Value @(
            ''
            'const scriptedPicker: {path: string | null} = {path: null}'
            'Object.assign(window, {archiveTest: scriptedPicker})'
            'api.pickArchive = async () => scriptedPicker.path'
            'api.pickSaveResult = async () => scriptedPicker.path'
            'api.pickSaveProgress = async () => scriptedPicker.path'
        )
        npm run build
        if ($LASTEXITCODE) { throw 'Archive UI fixture build failed' }
        cargo build --manifest-path src-tauri/Cargo.toml --bin dupscan --locked --features custom-protocol
        if ($LASTEXITCODE) { throw 'Archive UI fixture compilation failed' }
        Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR/debug/dupscan.exe" -Destination $output
    } finally { Pop-Location }
    $env:DUPSCAN_TEST_PACKAGE = Split-Path -Leaf $output
    node .sandbox_testdata/desktop.mjs picker
    if ($LASTEXITCODE) { throw 'Archive user interaction test failed' }
} finally {
    $env:DUPSCAN_TEST_PACKAGE = $oldPackage
    $env:CARGO_PROFILE_DEV_DEBUG = $oldDebug
    $env:CARGO_TARGET_DIR = $oldTarget
    Pop-Location
}
