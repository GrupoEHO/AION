param(
    [int]$Concurrency = 32,
    [string]$Duration = "3s",
    [string]$Warmup = "500ms"
)

$ErrorActionPreference = "Continue"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$BackendRoot = (Resolve-Path $PSScriptRoot).Path
$TasksRoot = Join-Path $BackendRoot "tasks"
$TmpBinDir = Join-Path $BackendRoot ".tmp-bins"
New-Item -ItemType Directory -Force -Path $TmpBinDir | Out-Null

$AionBin = Join-Path $RepoRoot "target\release\aion.exe"
$GoBin = "C:\Program Files\Go\bin\go.exe"
if (-not (Test-Path $GoBin)) { $GoBin = "go" }
$NodeBin = "C:\Program Files\nodejs\node.exe"
if (-not (Test-Path $NodeBin)) { $NodeBin = "node" }
$LoadGen = Join-Path $BackendRoot "loadgen\loadgen.exe"
$RustHarnessDir = Join-Path $BackendRoot "rust-harness"

$env:GOCACHE = Join-Path $BackendRoot ".go-cache"
$env:GOPATH = Join-Path $BackendRoot ".go-path"

# Precompute HMAC signature for Profile B using Node crypto
$HmacSig = (& $NodeBin -e "const c=require('node:crypto'); console.log(c.createHmac('sha256','bench-secret-key').update('alice:1700000000').digest('hex'))").Trim()

# Build 20-item batch payload for Profile C
$items = @()
for ($i = 1; $i -le 20; $i++) {
    if ($i % 5 -eq 0) {
        $items += @{ sku = "BADSKU"; qty = 1; price = 10.5 }
    } else {
        $items += @{ sku = " ab-$(1000 + $i) "; qty = (($i % 4) + 1); price = [math]::Round(9.99 * (($i % 3) + 1), 2) }
    }
}
$OrderBatchBody = (@{ currency = " mxn "; items = $items } | ConvertTo-Json -Depth 5 -Compress)

$Profiles = @(
    @{
        id = "A_json_quote"
        task = "01_quote_api"
        port = 18081
        method = "POST"
        path = "/v1/quote"
        body = '{"sku":" ab-100 ","qty":3,"unit_price":19.99,"tax_rate":0.16}'
        headers = @()
        env = @{}
    },
    @{
        id = "B_hmac_auth"
        task = "02_hmac_auth_gateway"
        port = 18082
        method = "GET"
        path = "/v1/me"
        body = ""
        headers = @("X-User:alice", "X-Timestamp:1700000000", "X-Signature:$HmacSig")
        env = @{ API_SECRET = "bench-secret-key" }
    },
    @{
        id = "C_order_pipeline_20"
        task = "04_order_pipeline"
        port = 18084
        method = "POST"
        path = "/v1/orders/process"
        body = $OrderBatchBody
        headers = @()
        env = @{}
    }
)

function Measure-StackProfile($stack, $exe, $argList, $profile) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = $argList
    $psi.WorkingDirectory = $TmpBinDir
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.EnvironmentVariables["AION_MODE"] = "prod"
    foreach ($k in $profile.env.Keys) {
        $psi.EnvironmentVariables[$k] = $profile.env[$k]
    }

    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $proc = [System.Diagnostics.Process]::Start($psi)
    try {
        $ready = $false
        while ($sw.ElapsedMilliseconds -lt 5000) {
            try {
                $r = Invoke-WebRequest -Uri "http://127.0.0.1:$($profile.port)/v1/health" -Method GET -UseBasicParsing -TimeoutSec 1
                if ($r.StatusCode -eq 200) { $ready = $true; break }
            } catch {}
            Start-Sleep -Milliseconds 15
        }
        $coldStartMs = [int]$sw.ElapsedMilliseconds
        if (-not $ready) {
            throw "Server $stack failed to start on port $($profile.port)"
        }

        $lgArgs = @("-url", "http://127.0.0.1:$($profile.port)$($profile.path)", "-method", $profile.method, "-c", "$Concurrency", "-d", $Duration, "-warmup", $Warmup)
        if ($profile.body) {
            $bodyPath = Join-Path $TmpBinDir "body_$($profile.id).json"
            [System.IO.File]::WriteAllText($bodyPath, $profile.body, (New-Object System.Text.UTF8Encoding($false)))
            $lgArgs += @("-body-file", $bodyPath)
        }
        foreach ($h in $profile.headers) { $lgArgs += @("-H", $h) }

        $lgOut = & $LoadGen @lgArgs | Out-String
        $lg = $lgOut | ConvertFrom-Json

        $proc.Refresh()
        $rssMb = [math]::Round($proc.WorkingSet64 / 1MB, 1)

        return [PSCustomObject]@{
            profile = $profile.id
            stack = $stack
            rps = $lg.rps
            avg_ms = $lg.avg_ms
            p50_ms = $lg.p50_ms
            p95_ms = $lg.p95_ms
            p99_ms = $lg.p99_ms
            errors = $lg.errors
            total_requests = $lg.total_requests
            cold_start_ms = $coldStartMs
            rss_mb = $rssMb
        }
    } finally {
        if (-not $proc.HasExited) {
            try { $proc.Kill() } catch {}
            $proc.WaitForExit(2000) | Out-Null
        }
        Start-Sleep -Milliseconds 150
    }
}

$allPerf = @()

foreach ($prof in $Profiles) {
    $task = $prof.task
    $taskDir = Join-Path $TasksRoot $task
    $aionFile = Join-Path $taskDir "reference.aion"
    $goFile = Join-Path $taskDir "reference.go"
    $nodeFile = Join-Path $taskDir "reference.mjs"
    $goExe = Join-Path $TmpBinDir "go_$task.exe"
    $rustExe = Join-Path $RustHarnessDir "target\release\task_$task.exe"
    $aotExe = Join-Path $RustHarnessDir "target\release\aot_$task.exe"

    & $GoBin build -o $goExe $goFile | Out-Null

    Write-Host "=== Perf Profile: $($prof.id) (c=$Concurrency, d=$Duration) ===" -ForegroundColor Cyan
    if (Test-Path $aotExe) {
        $allPerf += Measure-StackProfile "AION-AOT" $aotExe "" $prof
    }
    $allPerf += Measure-StackProfile "AION-run" $AionBin "run `"$aionFile`" --prod" $prof
    $allPerf += Measure-StackProfile "Go"   $goExe   "" $prof
    $allPerf += Measure-StackProfile "Node" $NodeBin "`"$nodeFile`"" $prof
    $allPerf += Measure-StackProfile "Rust" $rustExe "" $prof
}

$report = [PSCustomObject]@{
    timestamp = (Get-Date).ToString("o")
    concurrency = $Concurrency
    duration = $Duration
    warmup = $Warmup
    results = $allPerf
}
$reportPath = Join-Path $BackendRoot "last_perf_report.json"
$report | ConvertTo-Json -Depth 10 | Set-Content $reportPath -Encoding UTF8

Write-Host ""
Write-Host "=== HTTP RUNTIME PERFORMANCE BENCHMARK (AION vs Go vs Node vs Rust) ===" -ForegroundColor Yellow
$allPerf | Format-Table profile, stack, rps, p50_ms, p95_ms, p99_ms, rss_mb, cold_start_ms, errors -AutoSize
