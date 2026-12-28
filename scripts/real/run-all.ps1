# SPDX-License-Identifier: GPL-2.0
<#
.SYNOPSIS
  Runs every test of this kit of bcachefs reader, one after the other, and writes one result file to send back.
  The guide beside this file: GUIDE.txt (English), ANLEITUNG.txt (German).

.DESCRIPTION
  What it does, in this order:
    1. checks: the files are as they were packed, bcw.exe starts, there is enough free space
    2. test-real.ps1 -SelfTest: five small filesystems, compared with what Linux read
    3. corpus.py check-bundle: more filesystems, each answer compared with the one Linux gave
    4. corpus.py check-hostile: 640 damaged images; none may lead to a crash, a hang or a wrong answer
  It reads image files in this folder and no disk. It needs no administrator and no network, installs nothing and
  changes no setting. While it runs it asks Windows not to go to sleep; that ends with the script.

  Where it writes:
    this folder                    bcw-result-*.txt (the result) and state-* (what is done already)
    %LOCALAPPDATA%\bcwkit          unpacked images, removed at the end; a short path, as Windows has a limit

  It can be stopped at any time (Ctrl+C, close the window, restart the PC). Started again, it goes on where it was.
  To do everything again, delete the folder state-* first.

.PARAMETER QuietMinutes
  A step that shows no sign of life for so long is ended and counts as a hang.
.PARAMETER NeedGB
  How much free space the checks ask for.
.PARAMETER LimitSeconds
  How long one command of bcw.exe may take; then it is ended and counts as a hang. After three crashes or hangs in a
  row nothing more is tried with that part.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\run-all.ps1
#>
param([double]$QuietMinutes = 30, [int]$NeedGB = 4, [int]$LimitSeconds = 120)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Bcw = Join-Path $Here 'bcw.exe'
$Python = Join-Path $Here 'python\python.exe'
$Corpus = Join-Path $Here 'corpus\corpus.py'
$Bundle = Join-Path $Here 'bundle'
$FileList = Join-Path $Here 'FILES.txt'
$Expected = Join-Path $Here 'expected.txt'
$ScratchRoot = Join-Path $env:LOCALAPPDATA 'bcwkit'
$Utf8 = New-Object System.Text.UTF8Encoding($false)
$Steps = 4
$BlockedAdvice = 'Perhaps an antivirus program or another protection of Windows holds it back. Please switch nothing off and ' +
    'make no exception for it: this is a result too. Send the result file as it is.'
$StoppedByUser = -1073741510  # 0xC000013A, how Windows ends a program after Ctrl+C or with its window
$Script:Running = $null       # the program that runs now, to be ended if this script is stopped
$Script:Report = New-Object System.Collections.Generic.List[string]
$Script:Failed = New-Object System.Collections.Generic.List[string]  # the steps that failed, or what stopped the run
$Script:SecondClean = $true   # whether all that failed was clean in a second run

# ---- small helpers ----

function Say([string]$line) { Write-Host $line }

function Note([string]$line) { $Script:Report.Add($line) }

# A stop with a reason for the person at the PC; it goes into the result file too.
function Stop-Kit([string]$why) { throw $why }

function Quote-Path([string]$a) { if ($a -match '\s') { return '"' + $a + '"' } else { return $a } }

function Sha-Text([byte[]]$hash) { return ($hash | ForEach-Object { $_.ToString('x2') }) -join '' }

# 1 MB at a time: the 4 KB of OpenRead take minutes where an antivirus program looks at each read.
function File-Sha([string]$path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $s = New-Object System.IO.FileStream($path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read, 1MB)
    try { return Sha-Text $sha.ComputeHash($s) } finally { $s.Dispose() }
}

function Free-GB([string]$dir) {
    $drive = New-Object System.IO.DriveInfo([System.IO.Path]::GetPathRoot($dir))
    return [math]::Floor($drive.AvailableFreeSpace / 1GB)
}

# cmd's rd, as PowerShell 5.1 cannot remove paths of more than 260 characters.
function Remove-Folder([string]$dir) {
    if (Test-Path -LiteralPath $dir) { cmd /c "rd /s /q `"\\?\$dir`" 2>nul" | Out-Null }
}

function Read-Lines([string]$file) {
    if (-not (Test-Path -LiteralPath $file)) { return }
    return [System.IO.File]::ReadAllLines($file, $Utf8)
}

# "name = number" lines -> a dictionary; every other line is left out.
function Read-Counts([string[]]$lines) {
    $counts = @{}
    foreach ($line in $lines) {
        if ($line -match '^([a-z0-9_.]+) = (\d+)$') { $counts[$Matches[1]] = [long]$Matches[2] }
    }
    return $counts
}

# What of the step @step's expected counts is not there, one line each.
function Compare-Counts([hashtable]$want, [hashtable]$got, [string]$step) {
    $names = @($want.Keys | Where-Object { $_.StartsWith("$step.") } | Sort-Object)
    if (-not $names.Count) { "expected.txt says nothing of $step" }
    foreach ($name in $names) {
        $short = $name.Substring($step.Length + 1)
        if (-not $got.ContainsKey($short)) { "${short}: no number, expected $($want[$name])" }
        elseif ($got[$short] -ne $want[$name]) { "${short}: $($got[$short]), expected $($want[$name])" }
    }
}

# @text without the user: each of @places (path, what to write instead) however its separators are written, any other
# folder below Users, and the @names of the account and the PC as words of their own.
function Hide-Personal([string]$text, [object[]]$places, [string[]]$names) {
    foreach ($place in $places) {
        $parts = @($place[0] -split '[\\/]+' | Where-Object { $_ -ne '' } | ForEach-Object { [regex]::Escape($_) })
        if ($parts.Count) { $text = $text -replace ('(?i)[\\/]*' + ($parts -join '[\\/]+') + '(?![\w-])'), $place[1] }
    }
    $text = $text -replace '(?i)([\\/]+Users[\\/]+)[^\\/:*?"<>|\r\n]+', '$1USER'
    foreach ($name in $names) {
        if ($name.Length -ge 3) { $text = $text -replace ('(?i)(?<!\w)' + [regex]::Escape($name) + '(?!\w)'), 'HIDDEN' }
    }
    return $text
}

# ---- running a program ----

# The complete lines that were added to the file $follow.Path since the last call.
function Read-NewLines([hashtable]$follow) {
    if (-not (Test-Path -LiteralPath $follow.Path)) { return }
    $share = [System.IO.FileShare]::ReadWrite -bor [System.IO.FileShare]::Delete
    $s = New-Object System.IO.FileStream($follow.Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, $share)
    $buffer = New-Object System.IO.MemoryStream
    try {
        [void]$s.Seek($follow.Offset, [System.IO.SeekOrigin]::Begin)
        $s.CopyTo($buffer)
    } finally { $s.Dispose() }
    $bytes = $buffer.ToArray()
    $end = [Array]::LastIndexOf($bytes, [byte]10) + 1
    $follow.Offset += $end
    return $Utf8.GetString($bytes, 0, $end) -split "`r?`n" | Where-Object { $_ -ne '' }
}

# Ends $Script:Running and what it started.
function Stop-Running {
    $p = $Script:Running
    if ($p -and -not $p.HasExited) {
        cmd /c "taskkill /PID $($p.Id) /T /F >nul 2>nul" | Out-Null
        [void]$p.WaitForExit(10000)
    }
    $Script:Running = $null
}

# Runs @file with its output in @log.out and @log.err, and calls @onLine for each new line. Its answer: Code, Hung (no
# new line for @limit seconds, so it was ended), or NotStarted, why it could not be started. @clock: the file that counts
# the seconds of this step over all starts.
function Invoke-Program([string]$file, [string[]]$arguments, [string]$log, [double]$limit, [scriptblock]$onLine, [string]$clock) {
    $answer = [pscustomobject]@{ Code = $null; Hung = $false; NotStarted = $null }
    $before = 0
    if ($clock) { $before = [long]("0" + (@(Read-Lines $clock) + '0')[0]) }
    foreach ($old in "$log.out", "$log.err") { if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old } }
    try {
        $Script:Running = Start-Process -FilePath $file -ArgumentList (($arguments | ForEach-Object { Quote-Path $_ }) -join ' ') `
            -NoNewWindow -PassThru -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err"
        $null = $Script:Running.Handle  # without this, PowerShell 5.1 does not keep the exit code
    } catch {
        $answer.NotStarted = $_.Exception.Message
        return $answer
    }
    $follow = @{ Path = "$log.out"; Offset = [long]0 }
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    $seen = 0; $alive = 0; $shown = 0
    while ($true) {
        $ended = $Script:Running.WaitForExit(1000)
        $now = $watch.Elapsed.TotalSeconds
        if ($now - $seen -gt 90) {
            # a second lasted more than a minute: the PC slept, which is no hang of the program
            Say "  the PC was asleep for about $([int](($now - $seen) / 60)) minutes"
            Note "NOTE: the PC slept for $([int]($now - $seen)) s during this step; a hang said below can come from that"
            $alive = $now
        }
        $seen = $now
        foreach ($line in @(Read-NewLines $follow)) {
            $alive = $now
            if ($onLine -and (& $onLine $line)) { $shown = $now }
        }
        if ($clock) { [System.IO.File]::WriteAllText($clock, "$($before + [long]$now)", $Utf8) }
        if ($ended) { break }
        if ($now - $alive -gt $limit) {
            $answer.Hung = $true
            Stop-Running
            return $answer
        }
        if ($now - $shown -gt 60 -and $onLine) {
            Say "  still working ($([int]($now / 60)) minutes since this start of the step)"
            $shown = $now
        }
    }
    $answer.Code = $Script:Running.ExitCode
    $Script:Running = $null
    # Ctrl+C and a closed window end the program a moment before this script: wait for that here, so that a stop is not
    # taken for the end of the step.
    if ($answer.Code -eq $StoppedByUser) { Start-Sleep -Seconds 10 } elseif ($answer.Code -ne 0 -and $clock) { Start-Sleep -Seconds 2 }
    return $answer
}

# Stops the run if @file does not start and end well with @arguments; else the first line it printed.
function Assert-Starts([string]$file, [string[]]$arguments, [string]$what, [int]$code = 0) {
    $log = Join-Path $State 'starts'
    $r = Invoke-Program $file $arguments $log 60
    $why = if ($r.NotStarted) { $r.NotStarted } elseif ($r.Hung) { 'no answer within 60 seconds' }
    elseif ($r.Code -ne $code) { 'it ended with code {0} (0x{0:X8}): {1}' -f $r.Code, ((@(Read-Lines "$log.err") | Select-Object -Last 2) -join ' ') }
    if ($why) { Stop-Kit "$what could not start: $why. $BlockedAdvice" }
    return (@(Read-Lines "$log.out") + '')[0]
}

# ---- the steps ----

# Step 1, the files: each one in FILES.txt is there with the sha256 it was packed with.
function Assert-Files {
    $bad = @(); $count = 0
    $lines = @(@(Read-Lines $FileList) -match '^[0-9a-f]{64}  .')
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    foreach ($line in $lines) {
        $want, $name = $line.Substring(0, 64), $line.Substring(66)
        if ($watch.Elapsed.TotalSeconds -gt 10) { Say "  $count of $($lines.Count) files compared"; $watch.Restart() }
        $count++
        $path = Join-Path $Here $name
        try {
            if (-not (Test-Path -LiteralPath $path)) { throw 'it is missing' }
            if ((File-Sha $path) -ne $want) { throw 'it is not as it was packed' }
        } catch {
            if ($name -eq 'bcw.exe') { Stop-Kit "bcw.exe could not start: $($_.Exception.Message). $BlockedAdvice" }
            $bad += "${name}: $($_.Exception.Message)"
        }
    }
    if (-not $count) { Stop-Kit 'FILES.txt is missing beside this script. Unpack the whole zip and start the script in the unpacked folder.' }
    if ($bad.Count) {
        Stop-Kit "$($bad.Count) files of the kit are missing or changed; unpack the zip again into a new folder. $(($bad | Select-Object -First 5) -join '; ')"
    }
    return $count
}

# A failed step that says more of the PC than of bcw.exe is not finished: the next start does it again.
function Assert-Worth([string]$name) {
    if ((Free-GB $env:TEMP) -lt 1) { Stop-Kit 'The disk is full. Free some space and start again: it goes on with this step.' }
    [void](Assert-Starts $Bcw @('version') 'bcw.exe')
    if ($name -eq 'hostile') {
        $not = @(Read-Lines (Join-Path $State 'hostile.out') | Where-Object { $_ -match '^BAD: \S+: (not checked|could not start)' })
        if ($not.Count) { Stop-Kit "Not every image could be read; start again, it goes on with those. $($not[0])" }
    }
}

# One step: run by @run unless it was finished in an earlier start, then judged by @judge, which gives one line for each
# thing that is wrong. @show: the lines of its output for the result file.
function Invoke-Step([int]$number, [string]$name, [string]$title, [scriptblock]$run, [scriptblock]$judge, [scriptblock]$show) {
    $marker = Join-Path $State "$name.done"
    $clock = Join-Path $State "$name.seconds"
    Say ''
    Say "step $number of ${Steps}: $title"
    Note ''
    Note "== step $number of ${Steps}: $title"
    $earlier = Test-Path -LiteralPath $marker
    if (-not $earlier) {
        $r = & $run $clock
        if ($r.NotStarted) { Stop-Kit "$name could not start: $($r.NotStarted). $BlockedAdvice" }
        if ($r.Code -eq $StoppedByUser) { Stop-Kit 'This step was stopped. Start again: it goes on with it.' }
        $how = if ($r.Hung) { 'hang' } else { "exit $($r.Code)" }
    } else {
        $how = (@(Read-Lines $marker) + '')[0]
    }
    $bad = @()
    if ($how -eq 'hang') { $bad += "a hang: no sign of life for $QuietMinutes minutes, so this step was ended" }
    elseif ($how -ne 'exit 0') { $bad += "it ended with $how" }
    $bad += @(& $judge)
    if (-not $earlier) {
        if ($bad.Count) { Assert-Worth $name }
        [System.IO.File]::WriteAllText($marker, "$how`n", $Utf8)
    }
    $word = if ($bad.Count) { 'FAIL' } else { 'PASS' }
    Say "  $word$(if ($earlier) { ' (done in an earlier start)' })"
    Note "$word, $((@(Read-Lines $clock) + '?')[0]) seconds"
    foreach ($line in $bad) { Say "    $line"; Note "WRONG: $line" }
    foreach ($line in @(& $show)) { Note "    $line" }
    if ($bad.Count) {
        foreach ($line in @(Read-Lines (Join-Path $State "$name.err") | Select-Object -Last 40)) { Note "    stderr: $line" }
        $Script:Failed.Add("step $number")
        $again = @(Read-Lines (Join-Path $State "$name.out") | Where-Object { $_ -match '^hostile: FAIL, but clean in a second run' })
        if (-not $again.Count) { $Script:SecondClean = $false }
    }
}

# ---- the run ----

Say 'bcachefs reader: the tests of this kit. They read image files in this folder, and no disk of this PC.'
Say 'Stop at any time with Ctrl+C or by closing the window. Started again, it goes on where it was.'

$oldTemp, $oldTmp = $env:TEMP, $env:TMP
$lock = $null; $finished = $false; $State = $null; $Out = $null; $power = $null; $oldMode = 0
try {
    if (-not (Test-Path -LiteralPath $FileList)) {
        Stop-Kit 'FILES.txt is missing beside this script. Unpack the whole zip and start the script in the unpacked folder.'
    }
    # What is done already counts for this kit on this PC only; the PC's name is in it as a hash.
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $id = (Sha-Text $sha.ComputeHash($Utf8.GetBytes("$env:COMPUTERNAME $(File-Sha $FileList)"))).Substring(0, 8)
    $State = Join-Path $Here "state-$id"
    try {
        [void][System.IO.Directory]::CreateDirectory($State)
        $started = Join-Path $State 'started.txt'
        if (-not (Test-Path -LiteralPath $started)) {
            [System.IO.File]::WriteAllText($started, (Get-Date).ToString('yyyyMMdd-HHmmss') + "`n", $Utf8)
        }
    } catch {
        $State = $null
        Stop-Kit "This folder cannot be written to ($($_.Exception.Message)). Unpack the zip into a folder of your own, for example Downloads."
    }
    $Out = Join-Path $Here "bcw-result-$(@(Read-Lines $started)[0]).txt"

    # One run at a time: the lock is open as long as this script runs, however it ends.
    [void][System.IO.Directory]::CreateDirectory($ScratchRoot)
    try {
        $lock = [System.IO.File]::Open((Join-Path $ScratchRoot 'lock'), [System.IO.FileMode]::OpenOrCreate,
            [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
    } catch {
        $Out = $null
        Stop-Kit 'The kit already runs in another window. Wait for that one, or close it.'
    }
    # Scratch for unpacked images. What an earlier start left is removed; if Windows still holds it, the next number.
    foreach ($n in 1..9) {
        $scratch = Join-Path $ScratchRoot "$n"
        Remove-Folder $scratch
        if (-not (Test-Path -LiteralPath $scratch)) { break }
    }
    [void][System.IO.Directory]::CreateDirectory($scratch)
    $env:TEMP = $scratch; $env:TMP = $scratch

    # Two requests to Windows, both for this script and what it starts, both gone when it ends: do not go to sleep
    # (ES_CONTINUOUS and ES_SYSTEM_REQUIRED, 0x80000001), and show no window when a program crashes
    # (SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, 0x8003), as it would wait for a click.
    try {
        $power = Add-Type -PassThru -Namespace BcwKit -Name Requests -MemberDefinition @'
[DllImport("kernel32.dll")] public static extern uint SetThreadExecutionState(uint flags);
[DllImport("kernel32.dll")] public static extern uint SetErrorMode(uint mode);
'@
        $awake = $power::SetThreadExecutionState([uint32]2147483649)
        $oldMode = $power::SetErrorMode([uint32]32771)
        if ($awake -eq 0) { throw 'Windows refused' }
    } catch {
        $power = $null
        Say 'note: Windows could not be asked to stay awake. Please see to it that the PC does not go to sleep.'
        Note "NOTE: no request to stay awake: $($_.Exception.Message)"
    }

    Say ''
    Say "step 1 of ${Steps}: checks before the start"
    $kit = (@(@(Read-Lines $FileList) -match '^# kit ') + '# kit ?')[0].Substring(6)
    Note "kit: $kit"
    try {
        $os = Get-CimInstance Win32_OperatingSystem
        $pc = Get-CimInstance Win32_ComputerSystem
        Note "Windows: $($os.Caption) $($os.Version) build $($os.BuildNumber), $($os.OSArchitecture)"
        Note "machine: $($pc.Manufacturer) $($pc.Model); hypervisor present: $($pc.HypervisorPresent)"
    } catch {
        Note "Windows: $([Environment]::OSVersion.VersionString) (no more could be asked: $($_.Exception.Message))"
    }
    Note "PowerShell: $($PSVersionTable.PSVersion)"
    if (-not [Environment]::Is64BitOperatingSystem) { Stop-Kit 'This Windows is a 32-bit one; bcw.exe needs a 64-bit Windows.' }
    $files = Assert-Files
    Say "  $files files, all as they were packed"
    $free = Free-GB $scratch
    if ($free -lt $NeedGB) {
        Stop-Kit "There are $free GB free on the drive of $ScratchRoot, and $NeedGB GB are needed. Free some space and start again."
    }
    Say "  $free GB free, $NeedGB GB needed"
    $version = Assert-Starts $Bcw @('version') 'bcw.exe'
    if ($version -notmatch '^bcw ') { Stop-Kit "bcw.exe could not start: it answered '$version'. $BlockedAdvice" }
    Say "  bcw.exe starts: $version"
    $pythonVersion = Assert-Starts $Python @('-I', '--version') 'python.exe'
    [void](Assert-Starts $Python @('-I', $Corpus) 'corpus.py' 2)  # without arguments it prints its usage and ends with 2
    Say "  $pythonVersion starts (it is in the kit, nothing is installed)"
    Say '  PASS'
    Note "bcw.exe: $version"
    Note "Python: $pythonVersion"
    Note "$files files as packed; $free GB free"

    $want = Read-Counts @(Read-Lines $Expected)
    $limit = 60 * $QuietMinutes
    $Script:Count = 0

    # Step 2. test-real.ps1 writes its own result file; its last part, the lists of files, stays out of ours.
    $selfOut = Join-Path $State 'selftest.txt'
    $selfLines = { foreach ($l in @(Read-Lines $selfOut)) { if ($l.StartsWith('---- ')) { break } else { $l } } }
    Invoke-Step 2 'selftest' 'small filesystems, compared with what Linux read' {
        param($clock)
        $ps = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        Invoke-Program $ps @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $Here 'test-real.ps1'),
            '-SelfTest', '-LimitSeconds', "$LimitSeconds", '-Out', $selfOut) (Join-Path $State 'selftest') $limit {
            param($line)
            if ($line -match '^== self-test (\S+)') { Say "  $($Matches[1])"; $true }
        } $clock
    } {
        $got = @{}
        foreach ($l in @(& $selfLines)) { if ($l -match '^RESULT: PASS \((\d+) checks\)$') { $got['checks'] = [long]$Matches[1] } }
        Compare-Counts $want $got 'selftest'
    } $selfLines

    # Step 3.
    $bundleCounts = Join-Path $State 'bundle.toml'
    Invoke-Step 3 'bundle' 'more filesystems, each answer compared with the one of Linux' {
        param($clock)
        if (Test-Path -LiteralPath $bundleCounts) { Remove-Item -LiteralPath $bundleCounts }
        $Script:Count = 0
        Invoke-Program $Python @('-I', '-u', $Corpus, 'check-bundle', $Bundle, $Bcw, $bundleCounts, '--limit', "$LimitSeconds") (Join-Path $State 'bundle') $limit {
            param($line)
            if ($line -match '^(\S+)\s+(list|refus|read|damaged|ok)') { $Script:Count++; Say "  $($Script:Count) read: $($Matches[1])"; $true }
        } $clock
    } { Compare-Counts $want (Read-Counts @(Read-Lines $bundleCounts)) 'bundle' } {
        Read-Lines (Join-Path $State 'bundle.out')
        Read-Lines $bundleCounts | Where-Object { $_ -notmatch '^#' }
    }

    # Step 4. corpus.py keeps each finished row of images in hostile.jsonl, and leaves it out in the next start. A row
    # with a finding is read a second time; the finding stays, and the second run is said beside it.
    $rows = @{}
    foreach ($l in @(Read-Lines (Join-Path $Bundle 'hostile.tsv'))) {
        if (-not $l.StartsWith('#')) { $row = $l.Split("`t")[0]; $rows[$row] = 1 + $(if ($rows.ContainsKey($row)) { $rows[$row] } else { 0 }) }
    }
    $total = 0
    foreach ($n in $rows.Values) { $total += $n }
    $hostileCounts = Join-Path $State 'hostile.toml'
    $hostileOut = Join-Path $State 'hostile.out'
    $hostileArguments = @('-I', '-u', $Corpus, 'check-hostile', $Bundle, $Bcw, $hostileCounts, (Join-Path $State 'hostile.jsonl'),
        '--limit', "$LimitSeconds")
    $hostileLine = {
        param($line)
        if ($line -match '^(\S+)\s+(truncate|flip)-\S+\s+\S') {
            $Script:Count++
            if ($Script:Count % 8 -eq 0) { Say "  $($Script:Count) of $total damaged images read (now: $($Matches[1]))"; $true }
        } elseif ($line -match '^(\S+)\s+done earlier') {
            $Script:Count += $rows[$Matches[1]]
            Say "  $($Script:Count) of $total damaged images read ($($Matches[1]): in an earlier start)"
            $true
        }
    }
    Invoke-Step 4 'hostile' "$total damaged images: no crash, no hang, no wrong answer" {
        param($clock)
        $Script:Count = 0
        $r = Invoke-Program $Python $hostileArguments (Join-Path $State 'hostile') $limit $hostileLine $clock
        $again = @(Read-Lines $hostileOut | ForEach-Object { if ($_ -match '--rerun (\S+)$') { '--rerun'; $Matches[1] } })
        if ($again.Count -and -not $r.Hung) {
            Say "  something was found; reading $($again.Count / 2) rows of images a second time (the finding stays)"
            $Script:Count = 0
            $r = Invoke-Program $Python ($hostileArguments + $again) (Join-Path $State 'hostile') $limit $null $clock
        }
        $r
    } { Compare-Counts $want (Read-Counts @(Read-Lines $hostileCounts)) 'hostile' } {
        Read-Lines $hostileOut | Where-Object { $_ -notmatch '^\S+\s+(truncate|flip)-\S+\s+clean$' }
        Read-Lines $hostileCounts | Where-Object { $_ -notmatch '^#' }
    }
    $finished = $true
} catch {
    Say ''
    Say $_.Exception.Message
    Note ''
    Note "STOPPED: $($_.Exception.Message)"
    if ($_.Exception -isnot [System.Management.Automation.RuntimeException] -or $_.CategoryInfo.Category -ne 'OperationStopped') {
        Note "at: $($_.ScriptStackTrace)"
    }
    $Script:Failed.Add('stopped before the end')
    $Script:SecondClean = $false
    $finished = $true
} finally {
    # Also after Ctrl+C: end what runs, give everything back.
    Stop-Running
    if ($power) {
        [void]$power::SetThreadExecutionState([uint32]2147483648)  # ES_CONTINUOUS alone: the request ends
        [void]$power::SetErrorMode($oldMode)
    }
    if ($env:TEMP -ne $oldTemp) { Remove-Folder $env:TEMP }
    $env:TEMP, $env:TMP = $oldTemp, $oldTmp
    if ($lock) {
        $lock.Dispose()
        Remove-Folder $ScratchRoot
    }
    if (-not $finished) { Write-Host "`nStopped. Start it again the same way, and it goes on where it was." }
}

$result = if (-not $Script:Failed.Count) { 'RESULT: PASS' }
elseif ($Script:SecondClean) { "RESULT: FAIL, but clean in a second run ($($Script:Failed -join ', '))" }
else { "RESULT: FAIL ($($Script:Failed -join ', '))" }
if ($Out) {
    Say ''
    Say $result
    $places = @(, @($Here, 'KIT')) + @(, @($ScratchRoot, 'SCRATCH')) + @(, @("$env:USERPROFILE", 'USERPROFILE'))
    $text = Hide-Personal ($Script:Report -join "`r`n") $places @("$env:USERNAME", "$env:COMPUTERNAME")
    $head = "bcachefs reader, the run of one kit. Finished $((Get-Date).ToString('yyyy-MM-dd HH:mm:ss zzz')). Names of the user and the PC are left out."
    [System.IO.File]::WriteAllText($Out, "$head`r`n$text`r`n`r`n$result`r`n", $Utf8)
    Say "Please send back this one file: $Out"
}
if ($Script:Failed.Count) { exit 1 } else { exit 0 }
