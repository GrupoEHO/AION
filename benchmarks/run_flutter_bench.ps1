param(
    [string]$SubmissionsDir = "",
    [string]$FlutterBin = "",
    [string]$ReportOut = "benchmarks/last_flutter_report.json"
)

$ErrorActionPreference = "Stop"

$env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User")

if ([string]::IsNullOrWhiteSpace($FlutterBin)) {
    $cmd = Get-Command flutter -ErrorAction SilentlyContinue
    if ($cmd) {
        $FlutterBin = $cmd.Source
    } else {
        $candidates = @(
            "$env:USERPROFILE\Documents\repos\flutter\bin\flutter.bat",
            "C:\src\flutter\bin\flutter.bat",
            "C:\flutter\bin\flutter.bat",
            "$env:USERPROFILE\flutter\bin\flutter.bat",
            "$env:USERPROFILE\dev\flutter\bin\flutter.bat"
        )
        $found = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
        if ($found) {
            $FlutterBin = $found
        } else {
            throw "Flutter SDK not found. Pass -FlutterBin <path-to-flutter.bat>."
        }
    }
}

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")
if (-not [string]::IsNullOrWhiteSpace($SubmissionsDir) -and -not [System.IO.Path]::IsPathRooted($SubmissionsDir)) {
    $SubmissionsDir = Join-Path $RepoRoot $SubmissionsDir
}
$HarnessDir = Join-Path $PSScriptRoot "flutter-harness"
$LibDir = Join-Path $HarnessDir "lib"

if (-not (Test-Path $LibDir)) {
    New-Item -ItemType Directory -Path $LibDir | Out-Null
}

$TaskDirs = Get-ChildItem -Path (Join-Path $PSScriptRoot "tasks") -Directory | Sort-Object Name

foreach ($td in $TaskDirs) {
    $taskId = $td.Name
    $dartFile = if ([string]::IsNullOrWhiteSpace($SubmissionsDir)) {
        Join-Path $td.FullName "reference.dart"
    } else {
        Join-Path $SubmissionsDir "$taskId.dart"
    }
    $dest = Join-Path $LibDir "$taskId.dart"
    if (Test-Path $dartFile) {
        Copy-Item -Path $dartFile -Destination $dest -Force
    } elseif (Test-Path $dest) {
        Remove-Item -Path $dest -Force
    }
}

Write-Host ""
Write-Host "=== Flutter / Dart Benchmark Evaluator ===" -ForegroundColor Cyan
Write-Host "Flutter: $FlutterBin"
Write-Host "Context overhead (minimal prompt): ~150 est. tokens"
Write-Host ""

$Results = @()
Push-Location $HarnessDir
try {
    foreach ($td in $TaskDirs) {
        $taskId = $td.Name
        $dartFile = if ([string]::IsNullOrWhiteSpace($SubmissionsDir)) {
            Join-Path $td.FullName "reference.dart"
        } else {
            Join-Path $SubmissionsDir "$taskId.dart"
        }

        if (-not (Test-Path $dartFile)) {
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

        $rawContent = Get-Content -Path $dartFile -Raw
        $lines = ($rawContent -split "`r?`n").Count
        $bytes = (Get-Item $dartFile).Length
        $estTokens = [math]::Ceiling($bytes / 4.0)

        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        $analyzeOut = & $FlutterBin analyze --no-pub --no-fatal-infos --no-fatal-warnings "lib/$taskId.dart" 2>&1
        $compileOk = ($LASTEXITCODE -eq 0)

        $testOut = & $FlutterBin test --no-pub "test/${taskId}_test.dart" 2>&1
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
