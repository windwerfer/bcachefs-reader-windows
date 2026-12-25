# SPDX-License-Identifier: GPL-2.0
# Unit checks of run-all.ps1 that need no Wine: it parses, has nothing that Windows PowerShell 5.1 lacks, and its pure
# functions (taken out of the script by its syntax tree) answer as meant. usage: pwsh -File units-all.ps1 run-all.ps1
# Prints one line a check; the exit code is the number of wrong answers.
param([Parameter(Mandatory)][string]$Script)
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'

$path = (Resolve-Path $Script).Path
$tokens = $null; $errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
$bad = 0
if ($errors.Count) { foreach ($e in $errors) { "WRONG parse: $($e.Extent.StartLineNumber): $($e.Message)" }; exit 1 }
'ok: parses'

function Check([string]$what, [string]$got, [string]$want) {
    if ($got -ceq $want) { "ok: $what" } else { "WRONG: $what -> '$got', want '$want'"; $script:bad++ }
}

# What came after 5.1: a ? b : c, a && b, a || b, ??, ??=, ?. and ?[ ; and a letter outside ASCII, which 5.1 misreads
$later = 'QuestionMark', 'QuestionQuestion', 'QuestionQuestionEquals', 'QuestionDot', 'QuestionLBracket', 'AndAnd', 'OrOr'
$found = @($tokens | Where-Object { $later -contains "$($_.Kind)" } | ForEach-Object { "$($_.Extent.StartLineNumber): $($_.Text)" })
Check 'nothing newer than PowerShell 5.1' ($found -join '; ') ''
$text = [System.IO.File]::ReadAllText($path)
Check 'ASCII only' ([regex]::Match($text, '[^\x00-\x7F]').Value) ''

foreach ($name in 'Read-Counts', 'Compare-Counts', 'Hide-Personal', 'Quote-Path', 'Read-NewLines') {
    $f = @($ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true))
    if ($f.Count -ne 1) { "WRONG: run-all.ps1 has $($f.Count) functions $name"; exit 1 }
    . ([scriptblock]::Create($f[0].Extent.Text))
}
$Utf8 = New-Object System.Text.UTF8Encoding($false)

$want = Read-Counts @('# text', 'a.x = 2', 'a.y = 0', 'b.z = 1', 'x = y')
Check 'counts as expected' (@(Compare-Counts $want @{ x = 2; y = 0; more = 5 } 'a') -join '; ') ''
Check 'another count, and none' (@(Compare-Counts $want @{ x = 3 } 'a') -join '; ') 'x: 3, expected 2; y: no number, expected 0'
Check 'no counts at all' (@(Compare-Counts $want @{} 'b') -join '; ') 'z: no number, expected 1'
Check 'a step nothing is expected of' (@(Compare-Counts $want @{} 'c') -join '; ') 'expected.txt says nothing of c'

# The result must not name the user or the PC, however a program writes a path
$places = @(, @('C:\Users\Eva Muster\Downloads\kit', 'KIT')) + @(, @('C:\Users\Eva Muster', 'USERPROFILE'))
foreach ($c in @(
        @('at C:\Users\Eva Muster\Downloads\kit\bundle\a.img: x', 'at KIT\bundle\a.img: x'),
        @("'c:\\users\\eva muster\\downloads\\kit\\bcw.exe'", "'KIT\\bcw.exe'"),
        @('Z:/Users/Eva Muster/x', 'Z:/Users/USER/x'),
        @('C:\Users\Eva Muster\Downloads\kit-2\a', 'USERPROFILE\Downloads\kit-2\a'),
        @('\\?\C:\Users\EVAMUS~1\AppData', '\\?\C:\Users\USER\AppData'),
        @('D:\Users\somebody else\x', 'D:\Users\USER\x'),
        @('PASS on eva-pc by Eva Muster.', 'PASS on HIDDEN by HIDDEN.'),
        @('evaluated', 'evaluated'))) {
    Check "hidden in: $($c[0])" (Hide-Personal $c[0] $places @('Eva Muster', 'EVA-PC')) $c[1]
}
Check 'no name, no place' (Hide-Personal 'a b' @(, @('', 'X')) @('', 'a')) 'a b'

Check 'a path with a space is quoted' "$(Quote-Path 'C:\a b\c') $(Quote-Path 'C:\a')" '"C:\a b\c" C:\a'

# A log that grows: only whole lines, each once
$log = [System.IO.Path]::GetTempFileName()
$follow = @{ Path = $log; Offset = [long]0 }
$seen = foreach ($part in "one`r`ntw", '', "o`n`nthr", "ee`n") {
    [System.IO.File]::AppendAllText($log, $part)
    '<' + (@(Read-NewLines $follow) -join ',') + '>'
}
Remove-Item $log
Check 'the new lines of a log' ($seen -join '') '<one><><two><three>'
exit $bad
