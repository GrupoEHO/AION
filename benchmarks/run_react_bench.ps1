param(
    [string]$SubmissionsDir = "",
    [string]$ReportOut = "benchmarks/last_react_report.json"
)

$ErrorActionPreference = "Stop"

# Refresh PATH from Windows Registry so newly installed Node.js is always found
$env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User")

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
if (-not [string]::IsNullOrWhiteSpace($SubmissionsDir) -and -not [System.IO.Path]::IsPathRooted($SubmissionsDir)) {
    $SubmissionsDir = Join-Path $RepoRoot $SubmissionsDir
}
$HarnessDir = Join-Path $PSScriptRoot "react-harness"
$SrcDir = Join-Path $HarnessDir "src"
$TscBin = Join-Path $HarnessDir "node_modules\.bin\tsc.cmd"
$VitestBin = Join-Path $HarnessDir "node_modules\.bin\vitest.cmd"

if (-not (Test-Path $TscBin) -or -not (Test-Path $VitestBin)) {
    Write-Host "Installing React benchmark harness dependencies..." -ForegroundColor Cyan
    Push-Location $HarnessDir
    & npm.cmd install --no-audit --no-fund
    Pop-Location
}

if (-not (Test-Path $SrcDir)) {
    New-Item -ItemType Directory -Path $SrcDir | Out-Null
}

$TaskDirs = Get-ChildItem -Path (Join-Path $PSScriptRoot "tasks") -Directory | Sort-Object Name

# Stage all 6 task files into react-harness/src first so tsc checks cleanly
foreach ($td in $TaskDirs) {
    $taskId = $td.Name
    $tsxFile = if ([string]::IsNullOrWhiteSpace($SubmissionsDir)) {
        Join-Path $td.FullName "reference.tsx"
    } else {
        Join-Path $SubmissionsDir "$taskId.tsx"
    }
    $dest = Join-Path $SrcDir "$taskId.tsx"
    if (Test-Path $tsxFile) {
        Copy-Item -Path $tsxFile -Destination $dest -Force
    } elseif (Test-Path $dest) {
        Remove-Item -Path $dest -Force
    }
}

Write-Host ""
Write-Host "=== React + TypeScript Benchmark Evaluator ===" -ForegroundColor Cyan
Write-Host "Node: $(& node --version)"
Write-Host "Context overhead (minimal prompt): ~150 est. tokens"
Write-Host ""

$Results = @()
Push-Location $HarnessDir
try {
    foreach ($td in $TaskDirs) {
        $taskId = $td.Name
        $tsxFile = if ([string]::IsNullOrWhiteSpace($SubmissionsDir)) {
            Join-Path $td.FullName "reference.tsx"
        } else {
            Join-Path $SubmissionsDir "$taskId.tsx"
        }

        if (-not (Test-Path $tsxFile)) {
            $Results += [PSCustomObject]@{
                task = $taskId
                present = $false
                compile_ok = $false
                test_ok = $false
                lines = 0
                est_tokens = 0
            }
            continue
        }

        $rawContent = Get-Content -Path $tsxFile -Raw
        $lines = ($rawContent -split "`r?`n").Count
        $bytes = (Get-Item $tsxFile).Length
        $estTokens = [math]::Ceiling($bytes / 4.0)

        # Typecheck isolated task + run Vitest (allow harmless Node stderr warnings without terminating)
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        $tscOut = & $TscBin --noEmit --jsx react-jsx --strict --target ES2022 --module ESNext --moduleResolution bundler --skipLibCheck --esModuleInterop "src/$taskId.tsx" 2>&1
        $compileOk = ($LASTEXITCODE -eq 0)

        $vitestOut = & $VitestBin run "tests/$taskId.test.tsx" --reporter=dot 2>&1
        $testOk = ($LASTEXITCODE -eq 0)
        $ErrorActionPreference = $prevEap

        $Results += [PSCustomObject]@{
            task = $taskId
            present = $true
            compile_ok = $compileOk
            test_ok = $testOk
            lines = $lines
            est_tokens = [int]$estTokens
        }
    }
} finally {
    Pop-Location
}

$Results | Format-Table -AutoSize task, compile_ok, test_ok, lines, est_tokens

$Total = $Results.Count
$CompilePass = ($Results | Where-Object { $_.compile_ok }).Count
$TestPass = ($Results | Where-Object { $_.test_ok }).Count
$AvgTokens = [math]::Round(($Results | Measure-Object -Property est_tokens -Average).Average, 1)

$Summary = [PSCustomObject]@{
    timestamp = (Get-Date).ToString("o")
    submissions_dir = if ([string]::IsNullOrWhiteSpace($SubmissionsDir)) { "reference" } else { $SubmissionsDir }
    context_tokens_est = 150
    total_tasks = $Total
    compile_pass = $CompilePass
    test_pass = $TestPass
    avg_output_tokens_est = $AvgTokens
    tasks = $Results
}

$OutFull = Join-Path $RepoRoot $ReportOut
$Summary | ConvertTo-Json -Depth 10 | Set-Content -Path $OutFull -Encoding UTF8
Write-Host "Saved JSON report to $ReportOut" -ForegroundColor Green
Write-Host "Score: compile=$CompilePass/$Total | test=$TestPass/$Total | avg_out_tokens=$AvgTokens" -ForegroundColor Cyan

if ($CompilePass -ne $Total -or $TestPass -ne $Total) {
    exit 1
}
