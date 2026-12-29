# SPDX-License-Identifier: GPL-2.0
# `bcw mount` on Windows, seen from the outside: run by mount.sh in the test VM, as the user who sits at the desktop.
#   mount.ps1 -Dir DIR             everything; DIR holds bcw.exe and the images, and gets results.txt and done.txt
#   mount.ps1 -Dir DIR -Show IMG   only makes the drive and opens its folder in Explorer, for a picture
#   mount.ps1 -Start TASK ...      does that at the desktop, as a scheduled task, from an ssh session
#   mount.ps1 -Only admin          what an administrator meets, whom no permissions stop: from an ssh session, to
#                                  admin.txt
#   mount.ps1 -CtrlC PID           presses Ctrl+C in the console window of that process
# Each line of results.txt begins with PASS, FAIL or, for what is only measured or told, NOTE.
param([string]$Dir = 'C:\mount', [string]$Show, [int]$CtrlC, [int]$Runs = 3, [string]$Only = 'mixed,damaged,gone,ends,speed',
    [string]$Start)
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'
$Drive = 'X:'

if ($CtrlC) {
    # A process can press the key only in its own console: this one leaves its own and joins the other.
    $kernel = Add-Type -Name Kernel -Namespace Win -PassThru -MemberDefinition @'
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool FreeConsole();
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool AttachConsole(uint pid);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool SetConsoleCtrlHandler(IntPtr handler, bool add);
[DllImport("kernel32.dll", SetLastError=true)] public static extern bool GenerateConsoleCtrlEvent(uint key, uint group);
'@
    [void]$kernel::FreeConsole()
    if (-not $kernel::AttachConsole([uint32]$CtrlC)) { exit 1 }
    [void]$kernel::SetConsoleCtrlHandler([IntPtr]::Zero, $true)
    if (-not $kernel::GenerateConsoleCtrlEvent(0, 0)) { exit 2 }
    Start-Sleep -Milliseconds 500
    exit 0
}

if ($Start) {
    $what = if ($Show) { "-Show $Show" } else { "-Only $Only" }
    $run = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Minimized -File $PSCommandPath $what"
    # without administrator's rights, as programs of the desktop are
    $who = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Limited
    # 4: as a program that a user starts; a task has 7 else, and then waits for all others
    $how = New-ScheduledTaskSettingsSet -Priority 4
    $action = New-ScheduledTaskAction -Execute powershell.exe -Argument $run
    [void](Register-ScheduledTask -Force -TaskName $Start -Principal $who -Settings $how -Action $action)
    Start-ScheduledTask -TaskName $Start
    exit
}

$Bcw = Join-Path $Dir 'bcw.exe'
$Results = Join-Path $Dir $(if ($Only -eq 'admin') { 'admin.txt' } else { 'results.txt' })

function Say([string]$line) { Add-Content -LiteralPath $Results -Value $line -Encoding UTF8 }

function Check([string]$what, [bool]$ok, [string]$detail = '') {
    $word = if ($ok) { 'PASS' } else { 'FAIL' }
    Say "$word ${what}$(if ($detail) { ": $detail" })"
}

function DriveIsThere { [IO.Directory]::Exists("$Drive\") }

# What is running of bcw: a mount is two processes, the second one started by the first.
function BcwProcesses { @(Get-CimInstance Win32_Process -Filter "Name = 'bcw.exe'") }

# bcw mount in a console window of its own, once the drive is there. What it says goes to files.
function StartMount([string]$image) {
    $p = Start-Process -FilePath $Bcw -ArgumentList 'mount', (Join-Path $Dir $image), $Drive -PassThru `
        -WindowStyle Minimized -RedirectStandardOutput "$Dir\mount.out" -RedirectStandardError "$Dir\mount.err"
    [void]$p.Handle   # or its exit code is not kept
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (-not (DriveIsThere)) {
        if ($p.HasExited -or $clock.Elapsed.TotalSeconds -gt 60) {
            throw "no drive from ${image}: $(Get-Content -Raw "$Dir\mount.err")"
        }
        Start-Sleep -Milliseconds 20
    }
    $script:Ready = $clock.ElapsedMilliseconds
    $p
}

# Waits until the drive and every bcw process are gone: how long that took, in ms, or -1.
function WaitGone {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ((DriveIsThere) -or @(BcwProcesses).Count) {
        if ($clock.Elapsed.TotalSeconds -gt 30) { return -1 }
        Start-Sleep -Milliseconds 20
    }
    $clock.ElapsedMilliseconds
}

function PressCtrlC($p) {
    $presser = Start-Process powershell -WindowStyle Hidden -PassThru -Wait -ArgumentList '-NoProfile',
        '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-CtrlC', $p.Id
    if ($presser.ExitCode) { throw "Ctrl+C could not be pressed: $($presser.ExitCode)" }
}

function EndMount($p) {
    PressCtrlC $p
    $ms = WaitGone
    if ($ms -lt 0) { throw 'the drive does not end' }
    $p.WaitForExit()
}

# Every file below @root, as "sha256 path", and every folder as "folder path", in order.
function Manifest([string]$root) {
    $root = $root.TrimEnd('\') + '\'
    $lines = foreach ($e in Get-ChildItem -LiteralPath $root -Recurse -Force) {
        $path = $e.FullName.Substring($root.Length)
        if ($e.PSIsContainer) { "folder $path" }
        else { "$((Get-FileHash -LiteralPath $e.FullName -Algorithm SHA256).Hash) $path" }
    }
    @($lines | Sort-Object -CaseSensitive)
}

function Differ([string[]]$want, [string[]]$got) {
    @(Compare-Object -CaseSensitive -ReferenceObject @($want + 'end') -DifferenceObject @($got + 'end') |
        ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" })
}

# The copy that Explorer makes, by the same code, without its questions. It can return before it is done.
function ExplorerCopy([string]$to) {
    [void](New-Item -ItemType Directory $to)
    $shell = New-Object -ComObject Shell.Application
    # 4: no window, 16: yes to all, 512: no question about new folders, 1024: no window for errors
    $shell.NameSpace($to).CopyHere($shell.NameSpace("$Drive\").Items(), 4 + 16 + 512 + 1024)
}

function RobocopyTo([string]$to) {
    robocopy.exe "$Drive\" $to /E /R:0 /W:0 /NP /NFL /NDL /NJH > "$Dir\robocopy.txt"
    $LASTEXITCODE
}

function Export([string]$image, [string]$to) {
    # stderr goes to a file: PowerShell would take it for an error
    cmd /c "`"$Bcw`" export `"$Dir\$image`" `"$to`" > `"$Dir\export.txt`" 2>&1"
    if ($LASTEXITCODE) { throw "export of $image ended with $LASTEXITCODE" }
}

# "size path" of every file and "folder path" of every folder, as `dir /s` shows them.
function DirListing {
    cmd /u /c "dir /s /a /-c $Drive\ > `"$Dir\dir.txt`""
    $at = ''
    $lines = foreach ($line in Get-Content -LiteralPath "$Dir\dir.txt" -Encoding Unicode) {
        if ($line -match '^ Directory of X:\\(.*)$') { $at = $Matches[1] }
        elseif ($line -match '^\d\d/\d\d/\d{4}  \d\d:\d\d [AP]M +(<DIR>|\d+) +(.+)$') {
            $size, $name = $Matches[1], $Matches[2]
            if ($name -in '.', '..') { continue }
            $path = if ($at) { "$at\$name" } else { $name }
            if ($size -eq '<DIR>') { "folder $path" } else { "$size $path" }
        }
    }
    @($lines | Sort-Object -CaseSensitive)
}

# The same from `bcw list -R`, without what the trial leaves out of the drive.
function BcwListing([string]$image, [string[]]$leftOut) {
    cmd /c "`"$Bcw`" list -R `"$Dir\$image`" > `"$Dir\list.txt`""
    $lines = foreach ($line in Get-Content -LiteralPath "$Dir\list.txt" -Encoding UTF8) {
        $kind, $null, $size, $null, $path = $line -split ' ', 5
        if ($path -cin $leftOut) { continue }
        $path = $path -replace '/', '\'
        if ($kind -eq 'd') { "folder $path" } else { "$size $path" }
    }
    @($lines | Sort-Object -CaseSensitive)
}

function TestMixed {
    $image = "$Dir\mixed.img"
    $before = (Get-FileHash $image).Hash
    $p = StartMount 'mixed.img'
    Say "NOTE the drive was there after $script:Ready ms: $((Get-Content "$Dir\mount.out") -join ' / ')"
    $serial = @(cmd /c "vol $Drive")[1]
    Check 'the drive has a number' ($serial -match '[0-9A-F]{4}-[0-9A-F]{4}$' -and $serial -notmatch '0000-0000$') $serial
    $info = [IO.DriveInfo]::new($Drive)
    Say "NOTE Windows says: $($info.DriveFormat), $($info.DriveType), label $($info.VolumeLabel), $($info.TotalSize) bytes"

    $leftOut = 'left out/a:b.txt', 'left out/aux.c', 'left out/Readme', 'left out/link -> README'
    $want = @(BcwListing 'mixed.img' $leftOut)
    $got = @(DirListing)
    $diff = @(Differ $want $got)
    Check '1 dir /s has the names and sizes of bcw list -R' ($diff.Count -eq 0 -and $got.Count -gt 20) `
        "$($got.Count) entries; $($diff -join '; ')"
    $upper = [IO.File]::ReadAllText("$Drive\HELLO.TXT")
    Check '1 a file opens whatever the case of its name' ($upper -eq "Hello from bcachefs.`r`n")

    Export 'mixed.img' "$Dir\export"
    # export has the names that are left out here, as lookalikes
    $want = @(Manifest "$Dir\export" | Where-Object {
            $_ -notlike '*left out\*' -or $_ -clike '*left out\README' } |
        Where-Object { $_ -notlike '* bcw-*.txt' })
    ExplorerCopy "$Dir\explorer"
    $diff = @(Differ $want (Manifest "$Dir\explorer"))
    Check "2 Explorer's copy has the checksums of export" ($diff.Count -eq 0) "$($want.Count) entries; $($diff -join '; ')"
    $code = RobocopyTo "$Dir\robocopy"
    $diff = @(Differ $want (Manifest "$Dir\robocopy"))
    Check '2 robocopy has the checksums of export' ($diff.Count -eq 0 -and $code -lt 8) `
        "$($want.Count) entries, exit $code; $($diff -join '; ')"

    $file = "$Drive\hello.txt"
    $tries = [ordered]@{
        'new file'      = { [IO.File]::WriteAllText("$Drive\new.txt", 'x') }
        'new folder'    = { [void][IO.Directory]::CreateDirectory("$Drive\new") }
        'overwrite'     = { [IO.File]::WriteAllText($file, 'x') }
        'append'        = { [IO.File]::AppendAllText($file, 'x') }
        'delete'        = { [IO.File]::Delete($file) }
        'delete folder' = { [IO.Directory]::Delete("$Drive\empty folder") }
        'rename'        = { [IO.File]::Move($file, "$Drive\other.txt") }
        'attributes'    = { [IO.File]::SetAttributes($file, 'Hidden') }
        'time'          = { [IO.File]::SetLastWriteTime($file, (Get-Date)) }
        'permissions'   = {
            $acl = [IO.File]::GetAccessControl($file)
            $acl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new($env:USERNAME, 'FullControl', 'Allow'))
            [IO.File]::SetAccessControl($file, $acl)
        }
        'label'         = { $info.VolumeLabel = 'new' }
    }
    foreach ($what in $tries.Keys) {
        try { & $tries[$what]; Check "3 refused: $what" $false 'no error' }
        catch {
            # 5: access denied, 19: the medium is write protected; Directory.Delete says it in words only
            $why = $_.Exception.InnerException
            $code = $why.HResult -band 0xFFFF
            Check "3 refused: $what" ($code -in 5, 19 -or $why.Message -match "is denied\.$") "error ${code}: $($why.Message.Trim())"
        }
    }
    $diff = @(Differ $got @(DirListing))
    Check '3 the drive has the same entries afterwards' ($diff.Count -eq 0) ($diff -join '; ')
    EndMount $p
    Say "NOTE said at the end, exit $($p.ExitCode): $((Get-Content "$Dir\mount.err") -join ' / ')"
    Check '3 the image has the same sha256 afterwards' ((Get-FileHash $image).Hash -eq $before) $before
}

# The end of a mount in which something could not be read: it is said, and the file is named.
function CheckSaid([string]$what, $p, [string]$path) {
    $said = Get-Content -Raw "$Dir\mount.err"
    Check "${what}: exit code 6, and it is named" ($p.ExitCode -eq 6 -and $said -match "not read: $path\b") `
        "exit $($p.ExitCode): $(($said -split "`r?`n" | Where-Object { $_ -match '^bcw: ' }) -join ' / ')"
}

# A copy of the whole drive may not end as if @file were in it.
function CheckCopies([string]$what, [string]$file) {
    $code = RobocopyTo "$Dir\$what"
    Check "${what}: robocopy says that it failed" (($code -band 8) -ne 0 -and -not (Test-Path "$Dir\$what\$file")) `
        "exit $code; $((Select-String -LiteralPath "$Dir\robocopy.txt" -Pattern 'ERROR \d+').Line -join '; ')"
    ExplorerCopy "$Dir\$what-explorer"
    Check "${what}: Explorer's copy leaves nothing under its name" (-not (Test-Path "$Dir\$what-explorer\$file"))
}

# The entry gone.txt leads to nothing.
function TestGone {
    $p = StartMount 'gone.img'
    $names = [IO.Directory]::GetFiles("$Drive\") | Sort-Object
    Check 'gone: a damaged entry is listed' ("$names" -eq 'X:\a.txt X:\gone.txt X:\z.txt') "$names"
    try { [void][IO.File]::ReadAllBytes("$Drive\gone.txt"); Check 'gone: it gives an error' $false }
    catch { Check 'gone: it gives an error' ($_.Exception.InnerException.HResult -eq 0x8007045D) $_.Exception.InnerException.Message.Trim() }
    CheckCopies 'gone' 'gone.txt'
    EndMount $p
    CheckSaid 'gone' $p '/gone.txt'
}

# One that has the letter already stays, and the second one says why it does not start.
function TestLetterInUse {
    $first = StartMount 'mixed.img'
    $p = Start-Process -FilePath $Bcw -ArgumentList 'mount', (Join-Path $Dir 'mixed.img'), $Drive -PassThru -Wait `
        -WindowStyle Minimized -RedirectStandardOutput "$Dir\second.out" -RedirectStandardError "$Dir\second.err"
    $said = Get-Content -Raw "$Dir\second.err"
    Check 'a letter in use is said' ($p.ExitCode -eq 3 -and $said -match 'in use already' -and (DriveIsThere)) `
        "exit $($p.ExitCode): $(($said.Trim() -split "`n")[-1])"
    EndMount $first
}

# robocopy /B asks as a backup program does, so that no permission is looked at: what refuses then is bcw itself,
# which says that the medium is write protected (19) and not that access is denied (5). robocopy begins with the
# attributes of the folder, and then ends, with 0.
function TestAdmin {
    $p = StartMount 'mixed.img'
    [void](New-Item -ItemType Directory "$Dir\new")
    Set-Content -LiteralPath "$Dir\new\new.txt" -Value 'new'
    robocopy.exe "$Dir\new" "$Drive\" /B /R:0 /W:0 /NP /NJH /NJS > "$Dir\robocopy-b.txt"
    $code = $LASTEXITCODE
    $said = (Select-String -LiteralPath "$Dir\robocopy-b.txt" -Pattern 'ERROR \d+').Line -join '; '
    Check '3 refused by bcw itself, to an administrator' ($said -match 'ERROR 19 ') "exit $code; $said"
    Check '3 nothing new is there' (-not (Test-Path "$Drive\new.txt"))
    Stop-Process -Id $p.Id -Force
    [void](WaitGone)
}

# One checksum in documents\more.bin is wrong.
function TestDamaged {
    $p = StartMount 'damaged.img'
    $bad = "$Drive\documents\more.bin"
    try { [void][IO.File]::ReadAllBytes($bad); Check 'a damaged file gives an error' $false }
    catch { Check 'a damaged file gives an error' $true $_.Exception.InnerException.Message.Trim() }
    CheckCopies 'damaged' 'documents\more.bin'
    EndMount $p
    CheckSaid 'damaged' $p '/documents/more.bin'
}

function TestEnds {
    $ends = [ordered]@{
        'Ctrl+C'                         = { param($p) PressCtrlC $p }
        'Ctrl+C while a file is open'    = { param($p) $script:held = [IO.File]::OpenRead("$Drive\hello.txt"); PressCtrlC $p }
        'the first process killed'       = { param($p) Stop-Process -Id $p.Id -Force }
        'the second process killed'      = {
            param($p) Stop-Process -Force -Id (BcwProcesses | Where-Object ParentProcessId -eq $p.Id).ProcessId
        }
        'its window closed'              = { param($p) [void]$p.CloseMainWindow() }
    }
    foreach ($how in $ends.Keys) {
        $script:held = $null
        $p = StartMount 'mixed.img'
        if (@(BcwProcesses).Count -ne 2) { Check "4 two processes" $false }
        & $ends[$how] $p
        $ms = WaitGone
        $letter = (cmd /c "if exist $Drive\ (echo there) else (echo gone)")
        [void]$p.WaitForExit(5000)
        $listed = [IO.DriveInfo]::GetDrives().Name -contains "$Drive\"
        Check "4 $how" ($ms -ge 0 -and $letter -eq 'gone' -and -not $listed) `
            "gone after $ms ms, exit $($p.ExitCode), said: $((Get-Content "$Dir\mount.out", "$Dir\mount.err") -join ' / ')"
        if ($script:held) { $script:held.Dispose() }
        if ($ms -lt 0) { BcwProcesses | ForEach-Object { Stop-Process -Force -Id $_.ProcessId }; Start-Sleep 2 }
    }
}

function Time([scriptblock]$what) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    & $what
    [int]$clock.ElapsedMilliseconds
}

function Remove([string]$dir) { cmd /c "rd /s /q `"$dir`"" }

# Every run has a new drive, so that Windows has nothing of it in memory. The image itself is: it was just hashed.
function TestSpeed {
    foreach ($name in 'many', 'small', 'large') {
        [void](Get-FileHash "$Dir\$name.img")
        $ms = [ordered]@{}
        foreach ($run in 1..$Runs) {
            $ways = [ordered]@{
                'bcw export' = { Export "$name.img" "$Dir\out" }
                'robocopy'   = { if ((RobocopyTo "$Dir\out") -ge 8) { throw 'robocopy failed' } }
                'Explorer'   = { ExplorerCopy "$Dir\out" }
            }
            if ($name -eq 'many') {
                $ways['bcw list -R'] = { cmd /c "`"$Bcw`" list -R `"$Dir\many.img`" > NUL" }
                $ways['dir'] = { cmd /c "dir /s $Drive\ > NUL" }
                $ways['dir again'] = { cmd /c "dir /s $Drive\ > NUL" }
            }
            $p = $null
            foreach ($way in $ways.Keys) {
                if ($p -and $way -ne 'dir again') { EndMount $p; $p = $null }
                if (-not $p -and $way -notlike 'bcw *') { $p = StartMount "$name.img" }
                $ms[$way] = @($ms[$way]) + (Time $ways[$way])
                if (Test-Path "$Dir\out") {
                    $n = @(Get-ChildItem "$Dir\out" -Recurse -File).Count
                    $bytes = (Get-ChildItem "$Dir\out" -Recurse -File | Measure-Object Length -Sum).Sum
                    Say "NOTE $name, run $run, ${way}: $n files, $bytes bytes"
                    Remove "$Dir\out"
                }
            }
            if ($p) { EndMount $p }
        }
        foreach ($way in $ms.Keys) {
            $all = @($ms[$way] | Where-Object { $null -ne $_ })
            $median = @($all | Sort-Object)[[int][Math]::Floor($all.Count / 2)]
            Say "NOTE 5 $name, ${way}: median $median ms ($($all -join ', '))"
        }
    }
}

if ($Show) {
    [void](StartMount $Show)
    Start-Process explorer "$Drive\"
    Set-Content -LiteralPath "$Dir\shown.txt" -Value 'shown'
    exit
}
Set-Content -LiteralPath $Results -Value "NOTE $((Get-CimInstance Win32_OperatingSystem).Caption), $(Get-Date -Format s)" -Encoding UTF8
try {
    $parts = $Only -split ','
    if ('mixed' -in $parts) { TestMixed }
    if ('damaged' -in $parts) { TestDamaged }
    if ('gone' -in $parts) { TestGone }
    if ('ends' -in $parts) { TestEnds; TestLetterInUse }
    if ('admin' -in $parts) { TestAdmin }
    if ('speed' -in $parts) { TestSpeed }
}
catch { Check 'the script came to its end' $false "$_ $($_.ScriptStackTrace)" }
finally {
    BcwProcesses | ForEach-Object { Stop-Process -Force -Id $_.ProcessId -ErrorAction SilentlyContinue }
    if ($Only -ne 'admin') { Set-Content -LiteralPath "$Dir\done.txt" -Value 'done' }
}
