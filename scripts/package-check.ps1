$ErrorActionPreference = 'Stop'
Push-Location (Resolve-Path "$PSScriptRoot/..")
try {
    $version = (Get-Content -Raw -LiteralPath package.json | ConvertFrom-Json).version
    $installer = "DupScan_" + $version + "_x64-setup.exe"
    $exe = "src-tauri/target/release/dupscan.exe"
    $setup = "src-tauri/target/release/bundle/nsis/$installer"
    $zip = ".tools/bundle-check/node_modules/7zip-bin-full/win/x64/7z.exe"
    if (-not (Test-Path -LiteralPath $zip)) {
        npm install --prefix .tools/bundle-check --ignore-scripts --no-audit --no-fund 7zip-bin-full@26.6.0
        if ($LASTEXITCODE) { throw '7-Zip unavailable' }
    }
    & $zip t $setup
    if ($LASTEXITCODE) { throw 'NSIS payload damaged' }
    $target = ".sandbox_testdata/package-" + [Guid]::NewGuid().ToString('N')
    & $zip e $setup "-o$target" dupscan.exe
    if ($LASTEXITCODE) { throw 'NSIS extraction failed' }
    # Tauri sets the embedded bundle type to NSS during NSIS packaging, then restores UNK.
    @'
import hashlib, os, sys
from pathlib import Path
plain, packed = (Path(p).read_bytes() for p in sys.argv[1:])
marker = b'__TAURI_BUNDLE_TYPE_VAR_UNK'
nsis = b'__TAURI_BUNDLE_TYPE_VAR_NSS'
if plain.count(marker) != 1 or plain.replace(marker, nsis, 1) != packed:
    raise SystemExit('NSIS payload mismatch outside the expected Tauri bundle type')
for root in (str(Path.cwd()), os.environ.get("USERPROFILE")):
    if not root:
        continue
    for name in (root, root.replace("\\", "/")):
        for encoding in ("utf-8", "utf-16le"):
            if name.encode(encoding).lower() in plain.lower():
                raise SystemExit("Local build path found. Run scripts/env.ps1 and rebuild before packaging.")
print('NSIS payload verified, SHA256', hashlib.sha256(packed).hexdigest())
'@ | python - $exe "$target/dupscan.exe"
    if ($LASTEXITCODE) { throw 'Packaged executable mismatch' }
    $env:DUPSCAN_TEST_PACKAGE = Split-Path $target -Leaf
    try {
        node .sandbox_testdata/desktop.mjs exact partial archive
        if ($LASTEXITCODE) { throw 'Packaged application failed its WebView2 test' }
    } finally { Remove-Item Env:DUPSCAN_TEST_PACKAGE -ErrorAction SilentlyContinue }
    # Keep release assets in ignored build output. Publish them as GitHub Release assets.
    $artifacts = "src-tauri/target/release/artifacts"
    New-Item -ItemType Directory -Path $artifacts -Force | Out-Null
    Copy-Item -LiteralPath $exe -Destination "$artifacts/DupScan.exe" -Force
    Copy-Item -LiteralPath $setup -Destination "$artifacts/$installer" -Force
    Get-FileHash -LiteralPath "$artifacts/DupScan.exe","$artifacts/$installer" -Algorithm SHA256 |
        ForEach-Object { $_.Hash.ToLowerInvariant() + "  " + (Split-Path -Leaf $_.Path) } |
        Set-Content -Encoding ascii -LiteralPath "$artifacts/SHA256SUMS.txt"
    Get-Content -LiteralPath "$artifacts/SHA256SUMS.txt"
} finally { Pop-Location }
