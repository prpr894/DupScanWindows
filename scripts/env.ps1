$projectRoot = (Resolve-Path "$PSScriptRoot/..").Path
$env:CARGO_HOME = "$projectRoot\.tools\cargo"
$env:RUSTUP_HOME = "$projectRoot\.tools\rustup"
if (-not $env:PATH.StartsWith("$env:CARGO_HOME\bin;")) { $env:PATH = "$env:CARGO_HOME\bin;$env:PATH" }
if (-not "$env:PYTHONPATH".StartsWith("$projectRoot\.tools\python;")) { $env:PYTHONPATH = "$projectRoot\.tools\python;$env:PYTHONPATH" }
$env:npm_config_cache = "$projectRoot\.tools\npm-cache"
$env:PLAYWRIGHT_BROWSERS_PATH = "$projectRoot\.tools\browsers"
$env:TEMP = "$projectRoot\.sandbox_testdata\tmp"
$env:TMP = $env:TEMP
$env:CARGO_BUILD_JOBS = '8'
$env:CARGO_NET_RETRY = '5'
$env:CARGO_HTTP_TIMEOUT = '90'
New-Item -ItemType Directory -Path $env:TEMP -Force | Out-Null

# Rust embeds dependency paths in diagnostics and panic messages even after
# stripping symbols. Use encoded flags for paths that contain spaces.
$separator = [char]31
$flags = @()
if ($env:CARGO_ENCODED_RUSTFLAGS) {
    $flags = @($env:CARGO_ENCODED_RUSTFLAGS.Split($separator))
} elseif ($env:RUSTFLAGS) {
    $flags = @($env:RUSTFLAGS -split '\s+' | Where-Object { $_ })
}
foreach ($prefix in @($projectRoot, $projectRoot.Replace('\', '/'))) {
    $mapping = "--remap-path-prefix=$prefix=dupscan"
    if ($flags -cnotcontains $mapping) { $flags += $mapping }
}
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join $separator
