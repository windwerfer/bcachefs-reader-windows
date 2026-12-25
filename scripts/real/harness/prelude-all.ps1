# SPDX-License-Identifier: GPL-2.0
# Stand-ins for what run-all.ps1 calls and Linux does not have (check-run-all.sh loads this first): those of
# prelude.ps1, and here how a Windows program is started and ended. run-all.ps1 itself runs unchanged.
. (Join-Path $PSScriptRoot 'prelude.ps1')
$global:Harness = $PSScriptRoot

# Each program through start.sh, which writes its output to the two files and runs it under Wine.
function global:Start-Process([string]$FilePath, [string]$ArgumentList, [switch]$NoNewWindow, [switch]$PassThru,
    [string]$RedirectStandardOutput, [string]$RedirectStandardError) {
    if (-not (Test-Path -LiteralPath $FilePath) -and $FilePath -notlike '*powershell.exe') { throw "no such file: $FilePath" }
    Microsoft.PowerShell.Management\Start-Process -FilePath bash -NoNewWindow -PassThru -ArgumentList (
        "`"$global:Harness/start.sh`" `"$RedirectStandardOutput`" `"$RedirectStandardError`" `"$FilePath`" $ArgumentList")
}

# cmd's `rd /s /q "\\?\DIR"`, and `taskkill /PID N /T /F`: under Wine what a program started is no child of it.
function global:cmd {
    if ("$args" -match 'taskkill /PID (\d+)') {
        Stop-Process -Id $Matches[1] -Force -ErrorAction SilentlyContinue
        wineserver -k
    } elseif ("$args" -match '\\\\\?\\([^"]+)' -and (Test-Path -LiteralPath $Matches[1])) {
        Remove-Item -Recurse -Force -LiteralPath $Matches[1]
    }
}
