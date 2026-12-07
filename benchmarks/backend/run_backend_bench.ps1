param(
    [string]$AionDir = "",
    [string]$GoDir = "",
    [string]$NodeDir = "",
    [string]$RustDir = ""
)

$ErrorActionPreference = "Continue"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$BackendRoot = (Resolve-Path $PSScriptRoot).Path
$TasksRoot = Join-Path $BackendRoot "tasks"

$AionBin = Join-Path $RepoRoot "target\release\aion.exe"
if (-not (Test-Path $AionBin)) { $AionBin = Join-Path $RepoRoot "target\debug\aion.exe" }
$GoBin = "C:\Program Files\Go\bin\go.exe"
if (-not (Test-Path $GoBin)) { $GoBin = "go" }
$NodeBin = "C:\Program Files\nodejs\node.exe"
if (-not (Test-Path $NodeBin)) { $NodeBin = "node" }

$env:GOCACHE = Join-Path $BackendRoot ".go-cache"
$env:GOPATH = Join-Path $BackendRoot ".go-path"
$TmpBinDir = Join-Path $BackendRoot ".tmp-bins"
New-Item -ItemType Directory -Force -Path $TmpBinDir | Out-Null

$Tasks = @("01_quote_api", "02_hmac_auth_gateway", "03_audit_log_store", "04_order_pipeline")

function Get-FileStats($path) {
    $raw = Get-Content $path -Raw -Encoding UTF8
    $bytes = [System.Text.Encoding]::UTF8.GetByteCount($raw)
    $lines = ($raw -split "`r?`n").Count
    $tokens = [int][math]::Ceiling($bytes / 4.0)
    return @{ bytes = $bytes; lines = $lines; est_tokens = $tokens }
}

function Wait-Health($port, $timeoutMs = 5000) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $timeoutMs) {
        try {
            $resp = Invoke-WebRequest -Uri "http://127.0.0.1:$port/v1/health" -Method GET -UseBasicParsing -TimeoutSec 1
            if ($resp.StatusCode -eq 200) { return $true }
        } catch {}
        Start-Sleep -Milliseconds 40
    }
    return $false
}

function Run-HttpContractTests($testsObj) {
    $port = $testsObj.port
    $captures = @{}
    $passed = 0
    $failed = @()

    foreach ($c in $testsObj.cases) {
        $uri = "http://127.0.0.1:$port$($c.path)"
        $headers = @{}
        if ($c.headers) {
            foreach ($p in $c.headers.PSObject.Properties) {
                $val = [string]$p.Value
                foreach ($k in $captures.Keys) {
                    $val = $val.Replace("{{$k}}", [string]$captures[$k])
                }
                $headers[$p.Name] = $val
            }
        }

        $status = 0
        $respBody = ""
        try {
            $reqParams = @{
                Uri = $uri
                Method = $c.method
                Headers = $headers
                UseBasicParsing = $true
                TimeoutSec = 5
            }
            if ($null -ne $c.body) {
                $reqParams["ContentType"] = "application/json"
                $reqParams["Body"] = ($c.body | ConvertTo-Json -Depth 10 -Compress)
            }
            $resp = Invoke-WebRequest @reqParams
            $status = [int]$resp.StatusCode
            $respBody = $resp.Content
        } catch {
            if ($_.Exception.Response) {
                $status = [int]$_.Exception.Response.StatusCode.value__
                $sr = New-Object System.IO.StreamReader($_.Exception.Response.GetResponseStream())
                $respBody = $sr.ReadToEnd()
                $sr.Close()
            } else {
                $status = -1
                $respBody = $_.Exception.Message
            }
        }

        $caseOk = ($status -eq [int]$c.expect_status)
        if ($caseOk -and ($c.expect_json -or $c.capture)) {
            try {
                $parsed = $respBody | ConvertFrom-Json
                if ($c.expect_json) {
                    foreach ($ep in $c.expect_json.PSObject.Properties) {
                        $actual = $parsed.($ep.Name)
                        $expected = $ep.Value
                        $match = $false
                        if (($actual -is [ValueType]) -and ($expected -is [ValueType]) -and -not ($actual -is [bool]) -and -not ($expected -is [bool])) {
                            $match = ([math]::Abs([double]$actual - [double]$expected) -lt 0.0001)
                        } else {
                            $match = ([string]$actual -eq [string]$expected)
                        }
                        if (-not $match) {
                            $caseOk = $false
                            $failed += "$($c.name): field '$($ep.Name)' expected '$expected' got '$actual'"
                        }
                    }
                }
                if ($c.capture) {
                    foreach ($cp in $c.capture.PSObject.Properties) {
                        $captures[$cp.Name] = $parsed.($cp.Value)
                    }
                }
            } catch {
                $caseOk = $false
                $failed += "$($c.name): invalid JSON response '$respBody'"
            }
        } elseif (-not $caseOk) {
            $failed += "$($c.name): expected status $($c.expect_status) got $status ($respBody)"
        }

        if ($caseOk) { $passed++ }
    }

    return @{
        ok = ($failed.Count -eq 0)
        passed = $passed
        total = $testsObj.cases.Count
        failures = $failed
    }
}

function Start-And-Test($exe, $argList, $envMap, $testsObj, $workDir) {
    if ($testsObj.cleanup_files) {
        foreach ($cf in $testsObj.cleanup_files) {
            $fp = Join-Path $workDir $cf
            if (Test-Path $fp) { Remove-Item $fp -Force }
        }
    }

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = $argList
    $psi.WorkingDirectory = $workDir
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    if ($envMap) {
        foreach ($p in $envMap.PSObject.Properties) {
            $psi.EnvironmentVariables[$p.Name] = [string]$p.Value
        }
    }
    $psi.EnvironmentVariables["AION_MODE"] = "prod"

    $proc = [System.Diagnostics.Process]::Start($psi)
    try {
        $ready = Wait-Health -port $testsObj.port -timeoutMs 5000
        if (-not $ready) {
            return @{ ok = $false; passed = 0; total = $testsObj.cases.Count; failures = @("server failed to become healthy on port $($testsObj.port)") }
        }
        return Run-HttpContractTests -testsObj $testsObj
    } finally {
        if (-not $proc.HasExited) {
            try { $proc.Kill() } catch {}
            $proc.WaitForExit(2000) | Out-Null
        }
        if ($testsObj.cleanup_files) {
            foreach ($cf in $testsObj.cleanup_files) {
                $fp = Join-Path $workDir $cf
                if (Test-Path $fp) { Remove-Item $fp -Force }
            }
        }
    }
}

$results = @()
$RustHarnessDir = Join-Path $BackendRoot "rust-harness"

foreach ($task in $Tasks) {
    Write-Host "=== Testing $task ===" -ForegroundColor Cyan
    $taskDir = Join-Path $TasksRoot $task
    $testsObj = Get-Content (Join-Path $taskDir "tests.json") -Raw | ConvertFrom-Json

    $aionFile = if ($AionDir) { Join-Path $AionDir "$task.aion" } else { Join-Path $taskDir "reference.aion" }
    $goFile   = if ($GoDir)   { Join-Path $GoDir   "$task.go"   } else { Join-Path $taskDir "reference.go" }
    $nodeFile = if ($NodeDir) { Join-Path $NodeDir "$task.mjs"  } else { Join-Path $taskDir "reference.mjs" }
    $rustFile = if ($RustDir) { Join-Path $RustDir "$task.rs"   } else { Join-Path $taskDir "reference.rs" }

    # 1. AION
    $aionStats = Get-FileStats $aionFile
    $t0 = Get-Date
    $chkOut = & $AionBin check $aionFile 2>&1 | Out-String
    $aionCompileOk = ($LASTEXITCODE -eq 0)
    $aionCheckMs = [int]((Get-Date) - $t0).TotalMilliseconds
    $aionTest = if ($aionCompileOk) {
        Start-And-Test -exe $AionBin -argList "run `"$aionFile`" --prod" -envMap $testsObj.env -testsObj $testsObj -workDir $TmpBinDir
    } else {
        @{ ok = $false; passed = 0; total = $testsObj.cases.Count; failures = @("aion check failed") }
    }

    # 2. Go
    $goStats = Get-FileStats $goFile
    $goExe = Join-Path $TmpBinDir "go_$task.exe"
    $t0 = Get-Date
    & $GoBin build -o $goExe $goFile 2>&1 | Out-Null
    $goCompileOk = ($LASTEXITCODE -eq 0) -and (Test-Path $goExe)
    $goCheckMs = [int]((Get-Date) - $t0).TotalMilliseconds
    $goTest = if ($goCompileOk) {
        Start-And-Test -exe $goExe -argList "" -envMap $testsObj.env -testsObj $testsObj -workDir $TmpBinDir
    } else {
        @{ ok = $false; passed = 0; total = $testsObj.cases.Count; failures = @("go build failed") }
    }

    # 3. Node.js
    $nodeStats = Get-FileStats $nodeFile
    $t0 = Get-Date
    & $NodeBin --check $nodeFile 2>&1 | Out-Null
    $nodeCompileOk = ($LASTEXITCODE -eq 0)
    $nodeCheckMs = [int]((Get-Date) - $t0).TotalMilliseconds
    $nodeTest = if ($nodeCompileOk) {
        Start-And-Test -exe $NodeBin -argList "`"$nodeFile`"" -envMap $testsObj.env -testsObj $testsObj -workDir $TmpBinDir
    } else {
        @{ ok = $false; passed = 0; total = $testsObj.cases.Count; failures = @("node --check failed") }
    }

    # 4. Rust
    $rustStats = Get-FileStats $rustFile
    Copy-Item $rustFile (Join-Path $RustHarnessDir "src\$task.rs") -Force
    $t0 = Get-Date
    Push-Location $RustHarnessDir
    cargo build --release --offline --bin "task_$task" 2>&1 | Out-Null
    $rustCompileOk = ($LASTEXITCODE -eq 0)
    Pop-Location
    $rustCheckMs = [int]((Get-Date) - $t0).TotalMilliseconds
    $rustExe = Join-Path $RustHarnessDir "target\release\task_$task.exe"
    $rustTest = if ($rustCompileOk -and (Test-Path $rustExe)) {
        Start-And-Test -exe $rustExe -argList "" -envMap $testsObj.env -testsObj $testsObj -workDir $TmpBinDir
    } else {
        @{ ok = $false; passed = 0; total = $testsObj.cases.Count; failures = @("cargo build failed") }
    }

    $results += [PSCustomObject]@{
        task = $task
        aion = [PSCustomObject]@{ compile_ok = $aionCompileOk; test_ok = $aionTest.ok; passed = $aionTest.passed; total = $aionTest.total; lines = $aionStats.lines; est_tokens = $aionStats.est_tokens; check_ms = $aionCheckMs; failures = $aionTest.failures }
        go   = [PSCustomObject]@{ compile_ok = $goCompileOk;   test_ok = $goTest.ok;   passed = $goTest.passed;   total = $goTest.total;   lines = $goStats.lines;   est_tokens = $goStats.est_tokens;   check_ms = $goCheckMs;   failures = $goTest.failures }
        node = [PSCustomObject]@{ compile_ok = $nodeCompileOk; test_ok = $nodeTest.ok; passed = $nodeTest.passed; total = $nodeTest.total; lines = $nodeStats.lines; est_tokens = $nodeStats.est_tokens; check_ms = $nodeCheckMs; failures = $nodeTest.failures }
        rust = [PSCustomObject]@{ compile_ok = $rustCompileOk; test_ok = $rustTest.ok; passed = $rustTest.passed; total = $rustTest.total; lines = $rustStats.lines; est_tokens = $rustStats.est_tokens; check_ms = $rustCheckMs; failures = $rustTest.failures }
    }
}

$avgAion = [math]::Round((($results | ForEach-Object { $_.aion.est_tokens }) | Measure-Object -Average).Average, 1)
$avgGo   = [math]::Round((($results | ForEach-Object { $_.go.est_tokens })   | Measure-Object -Average).Average, 1)
$avgNode = [math]::Round((($results | ForEach-Object { $_.node.est_tokens }) | Measure-Object -Average).Average, 1)
$avgRust = [math]::Round((($results | ForEach-Object { $_.rust.est_tokens }) | Measure-Object -Average).Average, 1)

$report = [PSCustomObject]@{
    timestamp = (Get-Date).ToString("o")
    tasks = $results
    summary = [PSCustomObject]@{
        avg_tokens = [PSCustomObject]@{ aion = $avgAion; go = $avgGo; node = $avgNode; rust = $avgRust }
        savings_vs_go_pct   = [math]::Round((1.0 - ($avgAion / $avgGo)) * 100.0, 1)
        savings_vs_node_pct = [math]::Round((1.0 - ($avgAion / $avgNode)) * 100.0, 1)
        savings_vs_rust_pct = [math]::Round((1.0 - ($avgAion / $avgRust)) * 100.0, 1)
    }
}

$reportPath = Join-Path $BackendRoot "last_ai_report.json"
$report | ConvertTo-Json -Depth 10 | Set-Content $reportPath -Encoding UTF8

Write-Host ""
Write-Host "=== 4-WAY BACKEND CONTRACT & TOKEN BENCHMARK (AION vs Go vs Node vs Rust) ===" -ForegroundColor Yellow
$table = $results | ForEach-Object {
    [PSCustomObject]@{
        task = $_.task
        aion = "$(if ($_.aion.compile_ok -and $_.aion.test_ok) {'PASS'} else {'FAIL'}) ($($_.aion.est_tokens)t/$($_.aion.lines)L)"
        go   = "$(if ($_.go.compile_ok -and $_.go.test_ok) {'PASS'} else {'FAIL'}) ($($_.go.est_tokens)t/$($_.go.lines)L)"
        node = "$(if ($_.node.compile_ok -and $_.node.test_ok) {'PASS'} else {'FAIL'}) ($($_.node.est_tokens)t/$($_.node.lines)L)"
        rust = "$(if ($_.rust.compile_ok -and $_.rust.test_ok) {'PASS'} else {'FAIL'}) ($($_.rust.est_tokens)t/$($_.rust.lines)L)"
    }
}
$table | Format-Table -AutoSize
Write-Host "Avg output tokens: AION=$avgAion | Go=$avgGo ($($report.summary.savings_vs_go_pct)% fewer) | Node=$avgNode ($($report.summary.savings_vs_node_pct)% fewer) | Rust=$avgRust ($($report.summary.savings_vs_rust_pct)% fewer)" -ForegroundColor Green
