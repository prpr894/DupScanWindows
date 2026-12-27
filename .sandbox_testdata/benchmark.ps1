param([ValidateRange(1,51)][int]$Runs = 5)
$ErrorActionPreference = "Stop"
Push-Location (Resolve-Path "$PSScriptRoot/..")
try {
    if (Test-Path -LiteralPath ".tools/cargo/bin/cargo.exe") { . ./scripts/env.ps1 }
    if (-not (Test-Path -LiteralPath ".sandbox_testdata/bench/b/1299-copy.bin")) {
        python .sandbox_testdata/generate.py bench
        if ($LASTEXITCODE) { throw "Fixture generation failed" }
    }
    cargo build --release --locked --manifest-path src-tauri/Cargo.toml --example benchmark
    if ($LASTEXITCODE) { throw "Benchmark build failed" }
    $series = @()
    for ($i=0; $i -lt $Runs; $i++) {
        & .\src-tauri\target\release\examples\benchmark.exe | Out-Null
        if ($LASTEXITCODE) { throw "Benchmark failed" }
        $data = Get-Content .sandbox_testdata/benchmark.json -Raw | ConvertFrom-Json
        $series += $data
        Write-Output ("{0}: first {1:N2} ms, cached {2:N2} ms, {3:N2}x" -f ($i+1),$data.runs[0].totalMs,$data.runs[1].totalMs,$data.speedup)
    }
    ConvertTo-Json -InputObject $series -Depth 12 | Set-Content -Encoding utf8 -LiteralPath .sandbox_testdata/benchmark-series.json
    @'
import json, statistics
from pathlib import Path
series=json.loads(Path('.sandbox_testdata/benchmark-series.json').read_text(encoding='utf-8-sig'))
totals=[]
for i in range(2):
    runs=[s['runs'][i] for s in series]
    stages=[statistics.median(r['stages'][j]['elapsedMs'] for r in runs) for j in range(4)]
    totals.append(statistics.median(r['totalMs'] for r in runs))
    print(runs[0]['name'], 'median stage ms', [round(n,3) for n in stages], 'median total ms', round(totals[i],3))
print('Ratio of median totals: %.2fx' % (totals[0]/totals[1]))
'@ | python -
    if ($LASTEXITCODE) { throw "Benchmark aggregation failed" }
} finally { Pop-Location }
