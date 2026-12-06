param(
    [string]$SubmissionsDir = "",
    [string]$AionBin = "",
    [string]$ReportOut = "benchmarks/last_report.json"
)

$ErrorActionPreference = "Stop"

$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..")

if ([string]::IsNullOrWhiteSpace($AionBin)) {
    $DebugBin = Join-Path $RepoRoot "target\debug\aion.exe"
    $ReleaseBin = Join-Path $RepoRoot "target\release\aion.exe"
    if (Test-Path $DebugBin) {
        $AionBin = $DebugBin
    } elseif (Test-Path $ReleaseBin) {
        $AionBin = $ReleaseBin
    } else {
        $cmd = Get-Command aion -ErrorAction SilentlyContinue
        if ($cmd) {
            $AionBin = $cmd.Source
        } else {
            Write-Host "Building aion CLI binary..." -ForegroundColor Cyan
            Push-Location $RepoRoot
            cargo build -p aion-cli --bin aion
            Pop-Location
            $AionBin = $DebugBin
        }
    }
}

function Invoke-AionMcpBatch {
    param(
        [string]$BinPath,
        [array]$Requests
    )
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $BinPath
    $psi.Arguments = "mcp"
    $psi.WorkingDirectory = $RepoRoot.Path
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true

    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()

    foreach ($req in $Requests) {
        $line = ($req | ConvertTo-Json -Depth 12 -Compress)
        $proc.StandardInput.WriteLine($line)
    }
    $proc.StandardInput.Close()

    $stdout = $proc.StandardOutput.ReadToEnd()
    $stderr = $proc.StandardError.ReadToEnd()
    $proc.WaitForExit()

    $responses = @{}
    foreach ($l in ($stdout -split "`r?`n")) {
        $t = $l.Trim()
        if ($t.StartsWith("{")) {
            $obj = $t | ConvertFrom-Json
            if ($null -ne $obj.id) {
                $responses[[int]$obj.id] = $obj
            }
        }
    }
    return $responses
}

function Parse-McpToolPayload {
    param($Resp)
    if ($null -eq $Resp -or $null -eq $Resp.result -or $null -eq $Resp.result.content) {
        return $null
    }
    $txt = $Resp.result.content[0].text
    return ($txt | ConvertFrom-Json)
}

$TaskDirs = Get-ChildItem -Path (Join-Path $PSScriptRoot "tasks") -Directory | Sort-Object Name
$Results = @()

$SkillPath = Join-Path $RepoRoot ".agents\skills\aion-language\SKILL.md"
$ContextTokens = if (Test-Path $SkillPath) {
    [math]::Ceiling((Get-Item $SkillPath).Length / 4.0)
} else { 0 }

Write-Host ""
Write-Host "=== AION Benchmark Evaluator ===" -ForegroundColor Cyan
Write-Host "Binary: $AionBin"
Write-Host "Context overhead (SKILL.md): ~$ContextTokens est. tokens"
Write-Host ""

foreach ($td in $TaskDirs) {
    $taskId = $td.Name
    $aionFile = if ([string]::IsNullOrWhiteSpace($SubmissionsDir)) {
        Join-Path $td.FullName "reference.aion"
    } else {
        Join-Path $SubmissionsDir "$taskId.aion"
    }
    $simFile = Join-Path $td.FullName "sim.json"

    if (-not (Test-Path $aionFile)) {
        $Results += [PSCustomObject]@{
            task = $taskId
            present = $false
            compile_ok = $false
            auto_fix_ok = $false
            layout_ok = $false
            sim_ok = $false
            errors = -1
            warnings = 0
            applied_fixes = 0
            lines = 0
            est_tokens = 0
        }
        continue
    }

    $rawContent = Get-Content -Path $aionFile -Raw
    $lines = ($rawContent -split "`r?`n").Count
    $bytes = (Get-Item $aionFile).Length
    $estTokens = [math]::Ceiling($bytes / 4.0)
    $simSpec = Get-Content -Path $simFile -Raw | ConvertFrom-Json

    $reqs = @(
        @{ jsonrpc = "2.0"; id = 1; method = "tools/call"; params = @{ name = "aion_check"; arguments = @{ file_path = $aionFile } } },
        @{ jsonrpc = "2.0"; id = 2; method = "tools/call"; params = @{ name = "aion_check"; arguments = @{ file_path = $aionFile; auto_fix = $true } } },
        @{ jsonrpc = "2.0"; id = 3; method = "tools/call"; params = @{ name = "aion_layout_tree"; arguments = @{ file_path = $aionFile; viewport = "mobile" } } },
        @{ jsonrpc = "2.0"; id = 4; method = "tools/call"; params = @{ name = "aion_layout_tree"; arguments = @{ file_path = $aionFile; viewport = "desktop" } } },
        @{ jsonrpc = "2.0"; id = 5; method = "tools/call"; params = @{ name = "aion_sim"; arguments = @{ file_path = $aionFile; steps = $simSpec.steps; assert = $simSpec.assert } } }
    )

    $resps = Invoke-AionMcpBatch -BinPath $AionBin -Requests $reqs
    $chk = Parse-McpToolPayload $resps[1]
    $fix = Parse-McpToolPayload $resps[2]
    $mob = Parse-McpToolPayload $resps[3]
    $dsk = Parse-McpToolPayload $resps[4]
    $sim = Parse-McpToolPayload $resps[5]

    $compileOk = [bool]($chk -and $chk.ok)
    $autoFixOk = [bool]($fix -and $fix.ok)
    $mobOver = if ($mob -and $null -ne $mob.overflows) { $mob.overflows.Count } else { 0 }
    $dskOver = if ($dsk -and $null -ne $dsk.overflows) { $dsk.overflows.Count } else { 0 }
    $layoutOk = $compileOk -and ($mobOver -eq 0) -and ($dskOver -eq 0)
    $simOk = [bool]($sim -and $sim.ok)

    $Results += [PSCustomObject]@{
        task = $taskId
        present = $true
        compile_ok = $compileOk
        auto_fix_ok = $autoFixOk
        layout_ok = $layoutOk
        sim_ok = $simOk
        errors = if ($chk) { [int]$chk.error_count } else { -1 }
        warnings = if ($chk) { [int]$chk.warning_count } else { 0 }
        applied_fixes = if ($fix -and $null -ne $fix.applied_fixes) { [int]$fix.applied_fixes } else { 0 }
        mobile_overflows = $mobOver
        desktop_overflows = $dskOver
        lines = $lines
        est_tokens = [int]$estTokens
    }
}

$Results | Format-Table -AutoSize task, compile_ok, auto_fix_ok, layout_ok, sim_ok, errors, warnings, lines, est_tokens

$Total = $Results.Count
$CompilePass = ($Results | Where-Object { $_.compile_ok }).Count
$LayoutPass = ($Results | Where-Object { $_.layout_ok }).Count
$SimPass = ($Results | Where-Object { $_.sim_ok }).Count
$AvgTokens = [math]::Round(($Results | Measure-Object -Property est_tokens -Average).Average, 1)

$Summary = [PSCustomObject]@{
    timestamp = (Get-Date).ToString("o")
    submissions_dir = if ([string]::IsNullOrWhiteSpace($SubmissionsDir)) { "reference" } else { $SubmissionsDir }
    context_tokens_est = [int]$ContextTokens
    total_tasks = $Total
    compile_pass = $CompilePass
    layout_pass = $LayoutPass
    sim_pass = $SimPass
    avg_output_tokens_est = $AvgTokens
    tasks = $Results
}

$OutFull = Join-Path $RepoRoot $ReportOut
$Summary | ConvertTo-Json -Depth 10 | Set-Content -Path $OutFull -Encoding UTF8
Write-Host "Saved JSON report to $ReportOut" -ForegroundColor Green
Write-Host "Score: compile=$CompilePass/$Total | layout=$LayoutPass/$Total | sim=$SimPass/$Total | avg_out_tokens=$AvgTokens" -ForegroundColor Cyan

if ($CompilePass -ne $Total -or $LayoutPass -ne $Total -or $SimPass -ne $Total) {
    exit 1
}
