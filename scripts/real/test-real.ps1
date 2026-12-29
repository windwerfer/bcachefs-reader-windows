# SPDX-License-Identifier: GPL-2.0
<#
.SYNOPSIS
  bcachefs reader on a real Windows PC: reads a bcachefs filesystem with bcw.exe, read-only, and compares it with
  the manifest made on Linux. Writes one result file to send back. Guide: docs/real-windows-test.md.

.DESCRIPTION
  Never writes to any disk: it runs only bcw.exe's reading commands (version, show-super, list, cat, export
  into a folder in %TEMP% on another disk), and bcw.exe opens a disk for reading only. Nothing here changes a
  disk, a partition or a volume. A disk needs an administrator's PowerShell; an image file does not.

.EXAMPLE
  .\test-real.ps1 -SelfTest                         (each command of bcw.exe has 120 s, or -LimitSeconds)
  .\test-real.ps1                                   (lists the disks and asks which)
  .\test-real.ps1 -Disk 2 -Partition 1 -Manifest .\ssd.tsv
  .\test-real.ps1 -Disk 2 -Partition 2,3 -Manifest .\two.tsv   (one filesystem on two partitions)
  .\test-real.ps1 -Image D:\fs.img -Manifest .\fs.tsv
  .\test-real.ps1 -Image D:\a.img,D:\b.img -Manifest .\ab.tsv
#>
param(
    [switch]$SelfTest,
    [int]$Disk = -1,
    [int[]]$Partition = @(),
    [string[]]$Image,
    [string]$Manifest,
    [switch]$Encrypted,
    [string]$Out,
    [int]$LimitSeconds = 120
)

Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'
$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Bcw = Join-Path $Here 'bcw.exe'
$Utf8 = New-Object System.Text.UTF8Encoding($false)
$Report = New-Object System.Collections.Generic.List[string]
$Results = New-Object System.Collections.Generic.List[object]
$DiffsShown = 30
$Script:Passphrase = $null
$InARow = 3         # crashes or hangs one after the other that end the self-test: each may cost the whole limit
$Script:Broken = 0  # how many there are now

function Say([string]$line) {
    Write-Host $line
    $Report.Add($line)
}

function Record([string]$name, [bool]$ok, [string]$detail) {
    $word = if ($ok) { 'PASS' } else { 'FAIL' }
    $Results.Add([pscustomobject]@{ Name = $name; Ok = $ok })
    Say ("{0,-4} {1}: {2}" -f $word, $name, $detail)
}

function Skip([string]$name, [string]$why) {
    Say ("SKIP {0}: {1}" -f $name, $why)
}

# One argument as the C runtime and Rust's std split a command line.
function Quote-Arg([string]$a) {
    if ($a.Length -gt 0 -and $a -notmatch '[\s"]') { return $a }
    $sb = New-Object System.Text.StringBuilder
    [void]$sb.Append('"')
    $slashes = 0
    foreach ($ch in $a.ToCharArray()) {
        if ($ch -eq '\') { $slashes++; continue }
        if ($ch -eq '"') { [void]$sb.Append([char]'\', 2 * $slashes + 1) }
        elseif ($slashes) { [void]$sb.Append([char]'\', $slashes) }
        $slashes = 0
        [void]$sb.Append($ch)
    }
    [void]$sb.Append([char]'\', 2 * $slashes)
    [void]$sb.Append('"')
    return $sb.ToString()
}

# bcw.exe with @args: exit code, stdout (bytes, or its sha256 with -Hash), stderr. stdin is a pipe with the
# passphrase on it, or empty, so a locked filesystem is refused at once instead of waiting.
# -Log: with all that the engine logs, which bcw else shows only where something is lost.
function Invoke-Bcw([string[]]$Arguments, [switch]$Hash, [switch]$Log) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Bcw
    $psi.Arguments = ($Arguments | ForEach-Object { Quote-Arg $_ }) -join ' '
    $psi.UseShellExecute = $false
    if ($Log) { $psi.EnvironmentVariables['BCW_ENGINE_LOG'] = '1' }
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardErrorEncoding = $Utf8
    $p = [System.Diagnostics.Process]::Start($psi)
    $err = $p.StandardError.ReadToEndAsync()
    try {
        if ($Script:Passphrase) {
            $bytes = $Utf8.GetBytes($Script:Passphrase + "`n")
            $p.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
        }
        $p.StandardInput.Close()
    } catch [System.IO.IOException] {
        # bcw did not read it: it never asked
    }
    $stdout = $p.StandardOutput.BaseStream
    if ($SelfTest) { return Wait-Limited $p $stdout $err $Hash }
    if ($Hash) {
        $sha = [System.Security.Cryptography.SHA256]::Create()
        $data = ($sha.ComputeHash($stdout) | ForEach-Object { $_.ToString('x2') }) -join ''
    } else {
        $ms = New-Object System.IO.MemoryStream
        $stdout.CopyTo($ms)
        $data = $ms.ToArray()
    }
    $p.WaitForExit()
    return [pscustomobject]@{ Code = $p.ExitCode; Out = $data; Err = $err.Result }
}

# Ends bcw.exe, which is two processes: the one that was started here, and one of its own that reads.
function Stop-Bcw($p) {
    if ($env:OS -eq 'Windows_NT') { cmd /c "taskkill /PID $($p.Id) /T /F >nul 2>nul" | Out-Null }
    try { $p.Kill() } catch [System.InvalidOperationException] { }  # it has ended
}

# The same for the small images of the self-test, where a command that takes longer than $LimitSeconds hangs, or its
# crash shows a window: it is ended, with the code -1. $InARow of these or crashes in a row end the self-test.
function Wait-Limited($p, $stdout, $err, [bool]$hash) {
    $watch = [System.Diagnostics.Stopwatch]::StartNew()
    $ms = New-Object System.IO.MemoryStream
    $copy = $stdout.CopyToAsync($ms)
    $ended = $copy.Wait(1000 * $LimitSeconds) -and
        $p.WaitForExit([int][math]::Max(1000, 1000 * $LimitSeconds - $watch.ElapsedMilliseconds)) -and $err.Wait(10000)
    [byte[]]$data = New-Object byte[] 0
    if ($ended) {
        $code, $text = $p.ExitCode, $err.Result
        $data = $ms.ToArray()
    } else {
        Stop-Bcw $p
        $code, $text = -1, "no exit within $LimitSeconds s, so it was ended"
    }
    # bcw's own exit codes are small; Windows' for a crash are 0xC0000005 and such, negative here. Of a crash of its second
    # process bcw says so itself
    if ($code -lt 0 -or $code -gt 255 -or $text -match 'The part that reads the disk has stopped unexpectedly') { $Script:Broken++ } else { $Script:Broken = 0 }
    if ($Script:Broken -ge $InARow) { throw "stopped after $InARow crashes or hangs of bcw.exe in a row, the last: exit $code, $(Last-Lines $text 2)" }
    $out = $data
    if ($hash) { $out = ([System.Security.Cryptography.SHA256]::Create().ComputeHash($data) | ForEach-Object { $_.ToString('x2') }) -join '' }
    return [pscustomobject]@{ Code = $code; Out = $out; Err = $text }
}

function Last-Lines([string]$text, [int]$n) {
    $lines = @($text -split "`r?`n" | Where-Object { $_ -ne '' })
    return ($lines | Select-Object -Last $n) -join ' | '
}

# What bcw said last on stderr, if it failed.
function Fail-Text($r) {
    if ($r.Code -eq 0) { return '' }
    return Last-Lines $r.Err 2
}

# bcw's escaped path (UTF-8, \\ and \xHH) -> its bytes.
function Unescape-Bcw([string]$s) {
    $out = New-Object System.Collections.Generic.List[byte]
    $i = 0
    while ($i -lt $s.Length) {
        if ($s[$i] -eq '\' -and $i + 1 -lt $s.Length -and $s[$i + 1] -eq '\') {
            $out.Add(0x5c); $i += 2
        } elseif ($s[$i] -eq '\' -and $i + 3 -lt $s.Length -and $s[$i + 1] -eq 'x') {
            $out.Add([Convert]::ToByte($s.Substring($i + 2, 2), 16)); $i += 4
        } else {
            $len = if ([char]::IsHighSurrogate($s[$i])) { 2 } else { 1 }
            $out.AddRange($Utf8.GetBytes($s.Substring($i, $len))); $i += $len
        }
    }
    return , $out.ToArray()
}

# bytes -> the manifest's form: printable ASCII but `\` as itself, every other byte \xHH.
function Escape-Manifest([byte[]]$b) {
    $sb = New-Object System.Text.StringBuilder
    foreach ($c in $b) {
        if ($c -ge 0x21 -and $c -lt 0x7f -and $c -ne 0x5c) { [void]$sb.Append([char]$c) }
        else { [void]$sb.Append(('\x{0:x2}' -f $c)) }
    }
    return $sb.ToString()
}

# `bcw list -R` -> entries: Path (manifest form), Bytes, Kind, Perm, Size, Mtime, Target, Sha256.
function Parse-Listing([string]$text) {
    $entries = New-Object System.Collections.Generic.List[object]
    foreach ($line in ($text -split "`n")) {
        $line = $line.TrimEnd("`r")
        if ($line -eq '') { continue }
        $f = $line.Split([char[]]@(' '), 5)
        $rest, $target = $f[4], '-'
        if ($f[0] -eq 'l') {
            $k = $rest.LastIndexOf(' -> ')
            $target = Escape-Manifest (Unescape-Bcw $rest.Substring($k + 4))
            $rest = $rest.Substring(0, $k)
        }
        $bytes = Unescape-Bcw $rest
        $size = if ('f', 'l' -contains $f[0]) { $f[2] } else { '0' }
        $entries.Add([pscustomobject]@{
            Path = Escape-Manifest $bytes; Bytes = $bytes; Kind = $f[0]; Perm = $f[1]; Size = $size
            Mtime = $f[3]; Target = $target; Sha256 = '-'
        })
    }
    return $entries.ToArray()
}

function Is-LostFound([string]$path) {
    return $path -eq 'lost+found' -or $path.StartsWith('lost+found/')
}

# A manifest file (schema v1, bcachefs-test-images' lib/bti/manifest.py) -> path -> its fields, as one dictionary that tells case apart.
function Read-Manifest([string]$file) {
    $m = New-Object 'System.Collections.Generic.Dictionary[string,string[]]' ([StringComparer]::Ordinal)
    foreach ($line in [System.IO.File]::ReadAllLines($file, $Utf8)) {
        if ($line.StartsWith('# ') -or $line -eq '') { continue }
        $f = $line.Split("`t")
        if (-not (Is-LostFound $f[0])) { $m[$f[0]] = $f }
    }
    return , $m
}

function Write-Manifest($entries, [string]$file) {
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add("# path`tkind`tperm`tsize`tmtime`tsha256`ttarget (bytes as \xHH)")
    foreach ($e in ($entries | Sort-Object -Property Path -CaseSensitive)) {
        $lines.Add(($e.Path, $e.Kind, $e.Perm, $e.Size, $e.Mtime, $e.Sha256, $e.Target) -join "`t")
    }
    [System.IO.File]::WriteAllLines($file, $lines, $Utf8)
}

# What differs, as scripts/real/manifest.py compare counts it.
function Compare-Manifests($want, $got) {
    $diffs = New-Object System.Collections.Generic.List[string]
    $names = 'path', 'kind', 'perm', 'size', 'mtime', 'sha256', 'target'
    foreach ($p in $want.Keys) {
        if (-not $got.ContainsKey($p)) { $diffs.Add("missing on Windows: $p"); continue }
        $w, $g = $want[$p], $got[$p]
        $fields = @(1, 2, 6)
        if ('f', 'l' -contains $w[1]) { $fields += 3, 4 }
        if ($w[1] -eq 'f') { $fields += 5 }
        foreach ($i in $fields) {
            if ($w[$i] -cne $g[$i]) { $diffs.Add("${p}: $($names[$i]) $($w[$i]), Windows $($g[$i])") }
        }
    }
    foreach ($p in $got.Keys) {
        if (-not $want.ContainsKey($p)) { $diffs.Add("only on Windows: $p") }
    }
    return , $diffs
}

function File-Sha([string]$path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $s = New-Object System.IO.FileStream($path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read, 1MB)
    try { return ($sha.ComputeHash($s) | ForEach-Object { $_.ToString('x2') }) -join '' }
    finally { $s.Dispose() }
}

function Is-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    return (New-Object Security.Principal.WindowsPrincipal($id)).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator)
}

function WinFsp-Version {
    foreach ($key in 'HKLM:\SOFTWARE\WOW6432Node\WinFsp', 'HKLM:\SOFTWARE\WinFsp') {
        $props = Get-ItemProperty -Path $key -ErrorAction SilentlyContinue
        if ($props -and $props.PSObject.Properties['InstallDir']) {
            $dir = $props.InstallDir
            $dll = Join-Path $dir 'bin\winfsp-x64.dll'
            if (Test-Path -LiteralPath $dll) { return (Get-Item -LiteralPath $dll).VersionInfo.ProductVersion }
            return "installed in $dir"
        }
    }
    return $null
}

function Show-Disks {
    Get-Disk | Sort-Object Number | Format-Table -AutoSize Number, FriendlyName, BusType,
        @{ n = 'Size (GB)'; e = { [math]::Round($_.Size / 1GB, 1) } }, PartitionStyle, IsSystem, IsBoot |
        Out-Host
    Get-Partition | Sort-Object DiskNumber, PartitionNumber | Format-Table -AutoSize DiskNumber,
        PartitionNumber, @{ n = 'Size (GB)'; e = { [math]::Round($_.Size / 1GB, 1) } }, Type, DriveLetter |
        Out-Host
}

# Partition numbers, given as "2,3", "2 3" or 2,3: the members of one filesystem. 0 (the whole disk) stands alone.
function Partition-List($value) {
    $items = @($value | ForEach-Object { "$_" -split '[,\s]+' } | Where-Object { $_ -ne '' })
    if (-not $items.Count) { throw 'no partition number given' }
    $nums = @(foreach ($i in $items) {
        if ($i -notmatch '^\d{1,3}$') { throw "'$i' is not a partition number" }
        [int]$i
    })
    if ($nums.Count -gt 1 -and $nums -contains 0) { throw '0, the whole disk, cannot go with partitions' }
    if (@($nums | Select-Object -Unique).Count -ne $nums.Count) { throw "a partition is given twice: $($items -join ',')" }
    return , [int[]]$nums
}

# The device path of disk @n, or of its partitions @parts joined by ';' as bcw takes the members of one
# filesystem (0: the whole disk), after the checks.
function Disk-Path([int]$n, [int[]]$parts) {
    $d = Get-Disk -Number $n -ErrorAction SilentlyContinue
    if (-not $d) { throw "there is no disk $n" }
    if ($d.IsSystem -or $d.IsBoot) { throw "disk $n holds Windows itself; pick the disk with the bcachefs filesystem" }
    if ($parts[0] -eq 0) { return "\\.\PhysicalDrive$n" }
    $paths = foreach ($part in $parts) {
        $p = Get-Partition -DiskNumber $n -PartitionNumber $part -ErrorAction SilentlyContinue
        if (-not $p) { throw "disk $n has no partition $part" }
        "\\.\Harddisk${n}Partition$part"
    }
    return $paths -join ';'
}

# Removes the folder of an export, whose paths can be longer than 260 characters.
function Remove-Export([string]$dir) {
    if (Test-Path -LiteralPath $dir) { cmd /c "rd /s /q `"\\?\$dir`"" | Out-Null }
}

# The lines "NEW PATH: was OLD NAME" of bcw-renamed.txt -> old path (manifest form) -> new path. For names in folders
# that keep theirs. No path on Windows has a colon, so the first one ends the new path.
function Read-Renamed([string[]]$lines) {
    $new = New-Object 'System.Collections.Generic.Dictionary[string,string]' ([StringComparer]::Ordinal)
    foreach ($line in $lines) {
        $k = $line.IndexOf(': was ')
        $path = $line.Substring(0, $k)
        $folder = $path.Substring(0, $path.LastIndexOf('/') + 1)
        $new[(Escape-Manifest (Unescape-Bcw ($folder + $line.Substring($k + 6))))] = $path
    }
    return , $new
}

# An export of @source changes the names that Windows cannot hold to those in the list @expected, written by hand: every
# file of the native manifest @native is there with its data, and bcw's own list is that one. With --strict-names it is
# refused, and nothing is written.
function Test-Renamed([string]$source, $native, [string]$expected, [string]$tmpRoot) {
    $dir = Join-Path $tmpRoot ('bcw-export-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    $new = Read-Renamed ([System.IO.File]::ReadAllLines($expected, $Utf8))
    $files = @($native.Values | Where-Object { $_[1] -eq 'f' })
    $r = Invoke-Bcw @('export', $source, $dir)
    $wrong = New-Object System.Collections.Generic.List[string]
    if ($r.Err -notmatch "Export finished\. $($files.Count) files copied\.") { $wrong.Add("not $($files.Count) files copied") }
    foreach ($f in $files) {
        $path = if ($new.ContainsKey($f[0])) { $new[$f[0]] } else { $Utf8.GetString((Unescape-Bcw $f[0])) }
        try { $got = File-Sha ('\\?\' + (Join-Path $dir $path.Replace('/', '\'))) } catch { $got = 'not there' }
        if ($got -cne $f[5]) { $wrong.Add("$($f[0]) as ${path}: $got") }
    }
    try { $list = File-Sha ('\\?\' + (Join-Path $dir 'bcw-renamed.txt')) } catch { $list = 'not there' }
    if ($list -cne (File-Sha $expected)) { $wrong.Add('bcw-renamed.txt is not the list expected') }
    Record 'changed names' ($r.Code -eq 0 -and $new.Count -gt 0 -and $wrong.Count -eq 0) "exit $($r.Code), $($files.Count) files, $($new.Count) under a new name, $($wrong.Count) wrong $(Fail-Text $r)"
    foreach ($w in ($wrong | Select-Object -First $DiffsShown)) { Say "    $w" }
    Remove-Export $dir
    $r = Invoke-Bcw @('export', '--strict-names', $source, $dir)
    Record 'strict names' ($r.Code -eq 7 -and -not (Test-Path -LiteralPath $dir)) "exit $($r.Code), 7 wanted, and nothing written: $(Fail-Text $r)"
    Remove-Export $dir
}

# Every file's sha256: one export into %TEMP% if it fits there and is not on the disk read, else one
# `bcw cat` a file (slower, but any name and no space needed). --strict-names: each file is looked for under its own name.
function Hash-Files($entries, [string]$source, [string]$tmpRoot) {
    $files = @($entries | Where-Object { $_.Kind -eq 'f' })
    $total = [int64]0
    foreach ($e in $files) { $total += [int64]$e.Size }
    $how = 'cat'
    $drive = (Get-Item -LiteralPath $tmpRoot).PSDrive
    $tempPart = Get-Partition -DriveLetter $drive.Name -ErrorAction SilentlyContinue
    $tempDisk = if ($tempPart) { $tempPart.DiskNumber } else { -1 }
    if ($Disk -ge 0 -and $tempDisk -eq $Disk) {
        Say "note: %TEMP% is on disk $Disk, the disk read: no export, one cat a file"
    } elseif ($drive.Free -gt 2 * [double]$total + 1GB) {
        $dir = Join-Path $tmpRoot ('bcw-export-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
        $r = Invoke-Bcw @('export', '--strict-names', $source, $dir)
        if ($r.Code -eq 0) {
            $how = 'export'
            foreach ($e in $files) {
                $rel = $Utf8.GetString($e.Bytes).Replace('/', '\')
                $e.Sha256 = File-Sha ('\\?\' + (Join-Path $dir $rel))
            }
        } else {
            Say "note: export ended with exit $($r.Code) ($(Last-Lines $r.Err 1)); one cat a file instead"
        }
        Remove-Export $dir
    } else {
        Say "note: not $total bytes free twice over in $tmpRoot; one cat a file"
    }
    if ($how -eq 'cat') {
        $i = 0
        foreach ($e in $files) {
            $i++
            Write-Progress -Activity 'bcw cat' -Status "$i of $($files.Count)" -PercentComplete (100 * $i / [math]::Max(1, $files.Count))
            $r = Invoke-Bcw @('cat', $source, $e.Path) -Hash
            $e.Sha256 = if ($r.Code -eq 0) { $r.Out } else { "cat-exit-$($r.Code)" }
        }
        Write-Progress -Activity 'bcw cat' -Completed
    }
    return "$how, $($files.Count) files, $total bytes"
}

# The checks on @source; @want: the native manifest, or $null; @unclean: it must open as unclean; @renamed: the list of
# the names that an export must change, or $null. True if all passed.
function Test-Source([string]$name, [string]$source, [string]$want, [string]$keep, [bool]$unclean = $false, [string]$renamed) {
    Say ''
    Say "== $name : $source"
    $before = $Results.Count
    $r = Invoke-Bcw @('show-super', $source)
    $super = $Utf8.GetString($r.Out)
    Record 'show-super' ($r.Code -eq 0 -and $super -match 'UUID') "exit $($r.Code) $(Fail-Text $r)"
    if ($r.Err -match '\binvalid_sb_(layout|magic)\b') {
        Say "No bcachefs superblock on $source : pick the partition (or disk) that holds the filesystem."
    } elseif ($r.Code -eq 4 -and $r.Err -match 'passphrase_rejected') {
        Say 'The passphrase was refused: run again and type it once more.'
    } elseif ($r.Code -eq 4 -and $r.Err -match 'no_encryption_key|passphrase') {
        Say 'This filesystem is encrypted: run again with -Encrypted, which asks for the passphrase once.'
    }
    foreach ($l in @($super -split "`n" | Select-Object -First 12)) { if ($l.Trim()) { Say "    $($l.TrimEnd())" } }
    if ($super -match '(?m)^Devices:\s+(\d+)') {
        $members, $given = [int]$Matches[1], @($source -split ';').Count
        Say "    members: $members, given: $given"
        if ($members -gt $given) {
            Say "This filesystem has $members members, $given given: give all of them (-Partition 2,3 or -Image a.img,b.img); with one missing it reads degraded or not at all."
        }
    }
    $r = Invoke-Bcw @('list', $source) -Log
    Record 'list' ($r.Code -eq 0) "exit $($r.Code), $(@($Utf8.GetString($r.Out) -split "`n" | Where-Object { $_ }).Count) entries at the top $(Fail-Text $r)"
    $wasUnclean = $r.Err -match 'recovering from unclean shutdown'
    if ($unclean) {
        Record 'unclean' $wasUnclean 'opened as unclean (not cleanly unmounted), read-only: its journal read in memory'
    } elseif ($wasUnclean) {
        Say '    opened as unclean (not cleanly unmounted), read-only: its journal read in memory'
    }
    $r = Invoke-Bcw @('list', '-R', $source)
    $entries = @()
    if ($r.Code -eq 0) {
        $entries = @(Parse-Listing $Utf8.GetString($r.Out) | Where-Object { -not (Is-LostFound $_.Path) })
    }
    Record 'list -R' ($r.Code -eq 0) "exit $($r.Code), $($entries.Count) paths (lost+found left out) $(Fail-Text $r)"
    if ($r.Code -ne 0) { return $false }

    $native = $null
    if ($want) { $native = Read-Manifest $want }
    $sample = @($entries | Where-Object { $_.Kind -eq 'f' } | Sort-Object -Property { [int64]$_.Size } | Select-Object -Last 3)
    foreach ($e in $sample) {
        $r = Invoke-Bcw @('cat', $source, $e.Path) -Hash
        $ok = $r.Code -eq 0
        $detail = "exit $($r.Code), sha256 $($r.Out) $(Fail-Text $r)"
        if ($native -and $native.ContainsKey($e.Path)) {
            $ok = $ok -and $r.Out -eq $native[$e.Path][5]
            $detail += ", Linux $($native[$e.Path][5])"
        }
        Record "cat $($e.Path)" $ok $detail
    }
    Skip 'mount' 'not supported yet (docs/gaps.md G9): bcw.exe has no WinFsp mount'

    if ($renamed) { Test-Renamed $source $native $renamed $env:TEMP }
    $how = Hash-Files $entries $source $env:TEMP
    Write-Manifest $entries $keep
    Say "Windows manifest ($how): $keep"
    if ($native) {
        $got = Read-Manifest $keep
        $diffs = Compare-Manifests $native $got
        Record 'manifest' ($diffs.Count -eq 0) "$($native.Count) paths on Linux, $($got.Count) on Windows, $($diffs.Count) differences"
        foreach ($d in ($diffs | Select-Object -First $DiffsShown)) { Say "    $d" }
    } else {
        Skip 'manifest' 'no Linux manifest given (-Manifest): the Windows one is kept for a later comparison'
    }
    return -not (@($Results | Select-Object -Skip $before | Where-Object { -not $_.Ok }).Count)
}

# ---- main ----
if (-not (Test-Path -LiteralPath $Bcw)) { throw "bcw.exe is not next to this script ($Here)" }
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
if (-not $Out) { $Out = Join-Path (Get-Location) "bcw-result-$stamp.txt" }
if ($SelfTest) {
    # Windows shows no window when bcw.exe crashes, and neither collects nor sends a report of it (SetErrorMode as in
    # run-all.ps1, whose mode a PowerShell started by it does not keep).
    try {
        $mode = Add-Type -PassThru -Namespace BcwReal -Name Mode -MemberDefinition '[DllImport("kernel32.dll")] public static extern uint SetErrorMode(uint mode);'
        [void]$mode::SetErrorMode([uint32]32771)
    } catch {
        Write-Host "note: a crash may show a window: $($_.Exception.Message)"
    }
}
$os = Get-CimInstance Win32_OperatingSystem
$cs = Get-CimInstance Win32_ComputerSystem
$version = Invoke-Bcw @('version')
Say "bcachefs reader, real-Windows test, $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss zzz')"
Say "bcw.exe: $($Utf8.GetString($version.Out).Trim())"
Say "Windows: $($os.Caption) $($os.Version) build $($os.BuildNumber), $($os.OSArchitecture)"
Say "Machine: $($cs.Manufacturer) $($cs.Model); hypervisor present: $($cs.HypervisorPresent)"
Say "PowerShell: $($PSVersionTable.PSVersion); administrator: $(Is-Admin)"
$fsp = WinFsp-Version
if ($fsp) { Say "WinFsp: $fsp" } else { Say 'WinFsp: not installed (not needed yet: there is no mount; see README.txt)' }

$work = Join-Path $env:TEMP "bcw-real-$stamp"
New-Item -ItemType Directory -Path $work | Out-Null
$all = $true
try {
    if ($SelfTest) {
        # one manifest a filesystem, ROW.tsv; its image ROW.img, or its members ROW-0.img, ROW-1.img, ...; and
        # ROW.renamed, if it has names that Windows cannot hold
        $dir = Join-Path $Here 'selftest'
        foreach ($tsv in Get-ChildItem -LiteralPath $dir -Filter *.tsv) {
            $row = $tsv.BaseName
            $imgs = @(Get-ChildItem -LiteralPath $dir -Filter *.img | Where-Object { $_.BaseName -cmatch ('^' + [regex]::Escape($row) + '(-\d+)?$') } |
                Sort-Object Name | ForEach-Object { $_.FullName })
            if (-not $imgs.Count) { Record "self-test $row" $false 'no image beside its manifest'; $all = $false; continue }
            $keep = Join-Path $work "$row.windows.tsv"
            $renamed = Join-Path $dir "$row.renamed"
            if (-not (Test-Path -LiteralPath $renamed)) { $renamed = $null }
            $all = (Test-Source "self-test $row" ($imgs -join ';') $tsv.FullName $keep ($row -ceq 'unclean') $renamed) -and $all
        }
    } else {
        if ($Image) {
            $source = @($Image | ForEach-Object { (Resolve-Path -LiteralPath $_).Path }) -join ';'
        } else {
            if (-not (Is-Admin)) { throw 'reading a disk needs an administrator: start PowerShell with "Run as administrator"' }
            if ($Disk -lt 0) {
                Show-Disks
                $Disk = [int](Read-Host 'Number of the disk with the bcachefs filesystem')
                if (-not $Partition) {
                    $Partition = Partition-List (Read-Host 'Its partition number; several for one filesystem on more than one, e.g. 2,3 (0: the whole disk, no partition table)')
                }
            }
            $parts = [int[]]@(0)
            if ($Partition) { $parts = Partition-List $Partition }
            $d = Get-Disk -Number $Disk
            Say "Disk $Disk : $($d.FriendlyName), $($d.BusType), $($d.Size) bytes, $($d.PartitionStyle), partition $($parts -join ',')"
            $source = Disk-Path $Disk $parts
        }
        if ($Encrypted) {
            $secure = Read-Host 'Passphrase' -AsSecureString
            $Script:Passphrase = [Runtime.InteropServices.Marshal]::PtrToStringUni(
                [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure))
        }
        $want = $null
        if ($Manifest) { $want = (Resolve-Path -LiteralPath $Manifest).Path }
        $all = Test-Source 'filesystem' $source $want (Join-Path $work 'windows.tsv')
    }
} catch {
    Record 'run' $false $_.Exception.Message
    $all = $false
} finally {
    $Script:Passphrase = $null
}

Say ''
$fails = @($Results | Where-Object { -not $_.Ok }).Count
if ($all -and $fails -eq 0) { Say "RESULT: PASS ($($Results.Count) checks)" }
else { Say "RESULT: FAIL ($fails of $($Results.Count) checks failed)" }
$Report.Add('')
foreach ($m in Get-ChildItem -LiteralPath $work -Filter *.tsv) {
    $Report.Add("---- $($m.Name)")
    $Report.AddRange([System.IO.File]::ReadAllLines($m.FullName, $Utf8))
}
[System.IO.File]::WriteAllLines($Out, $Report, $Utf8)
Write-Host "Result file: $Out  (send this one file back)"
if ($all -and $fails -eq 0) { exit 0 } else { exit 1 }
