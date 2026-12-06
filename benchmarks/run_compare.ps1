param(
    [string]$AionSubmissionsDir = "",
    [string]$ReactSubmissionsDir = "",
    [string]$FlutterSubmissionsDir = ""
)

$ErrorActionPreference = "Continue"

$AionScript = Join-Path $PSScriptRoot "run_aion_bench.ps1"
$ReactScript = Join-Path $PSScriptRoot "run_react_bench.ps1"
$FlutterScript = Join-Path $PSScriptRoot "run_flutter_bench.ps1"

if ([string]::IsNullOrWhiteSpace($AionSubmissionsDir)) {
    & powershell -ExecutionPolicy Bypass -File $AionScript
} else {
    & powershell -ExecutionPolicy Bypass -File $AionScript -SubmissionsDir $AionSubmissionsDir
}

if ([string]::IsNullOrWhiteSpace($ReactSubmissionsDir)) {
    & powershell -ExecutionPolicy Bypass -File $ReactScript
} else {
    & powershell -ExecutionPolicy Bypass -File $ReactScript -SubmissionsDir $ReactSubmissionsDir
}

if ([string]::IsNullOrWhiteSpace($FlutterSubmissionsDir)) {
    & powershell -ExecutionPolicy Bypass -File $FlutterScript
} else {
    & powershell -ExecutionPolicy Bypass -File $FlutterScript -SubmissionsDir $FlutterSubmissionsDir
}

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
$aionRep = Get-Content (Join-Path $RepoRoot "benchmarks/last_report.json") -Raw | ConvertFrom-Json
$reactRep = Get-Content (Join-Path $RepoRoot "benchmarks/last_react_report.json") -Raw | ConvertFrom-Json
$flutterRep = Get-Content (Join-Path $RepoRoot "benchmarks/last_flutter_report.json") -Raw | ConvertFrom-Json

Write-Host ""
Write-Host "=== 3-WAY COMPARISON: AION vs React+TS vs Flutter ===" -ForegroundColor Yellow

$rows = @()
for ($i = 0; $i -lt $aionRep.tasks.Count; $i++) {
    $a = $aionRep.tasks[$i]
    $r = $reactRep.tasks[$i]
    $f = $flutterRep.tasks[$i]
    $rows += [PSCustomObject]@{
        task = $a.task
        aion_ok = ($a.compile_ok -and $a.layout_ok -and $a.sim_ok)
        react_ok = ($r.compile_ok -and $r.test_ok)
        flutter_ok = ($f.compile_ok -and $f.test_ok)
        aion_tok = $a.est_tokens
        react_tok = $r.est_tokens
        flutter_tok = $f.est_tokens
        vs_react = "$([math]::Round((1.0 - ($a.est_tokens / [math]::Max(1, $r.est_tokens))) * 100.0, 1))%"
        vs_flutter = "$([math]::Round((1.0 - ($a.est_tokens / [math]::Max(1, $f.est_tokens))) * 100.0, 1))%"
    }
}

$rows | Format-Table -AutoSize

$vsReactAvg = [math]::Round((1.0 - ($aionRep.avg_output_tokens_est / [math]::Max(1, $reactRep.avg_output_tokens_est))) * 100.0, 1)
$vsFlutterAvg = [math]::Round((1.0 - ($aionRep.avg_output_tokens_est / [math]::Max(1, $flutterRep.avg_output_tokens_est))) * 100.0, 1)
Write-Host "Avg output tokens: AION=$($aionRep.avg_output_tokens_est) | React+TS=$($reactRep.avg_output_tokens_est) ($vsReactAvg% fewer in AION) | Flutter=$($flutterRep.avg_output_tokens_est) ($vsFlutterAvg% fewer in AION)" -ForegroundColor Green
