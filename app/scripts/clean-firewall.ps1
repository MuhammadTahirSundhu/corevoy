# Deletes the Windows firewall rules that test copies of Corevoy left behind, and shows what stays.
# Only rules whose program is a build or test copy. The rules of the installed Corevoy and of all other programs stay.
# Use: powershell -NoProfile -ExecutionPolicy Bypass -File scripts\clean-firewall.ps1          Windows asks once for permission.
param([switch]$Elevated)
$ErrorActionPreference = 'Stop'
$log = Join-Path $env:TEMP 'corevoy-firewall.txt'
if (-not $Elevated) {
    Remove-Item $log -ErrorAction SilentlyContinue
    Write-Host 'This takes a few minutes. Windows asks for permission first.'
    Start-Process powershell -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"", '-Elevated'
    if (Test-Path $log) { Get-Content $log } else { Write-Host 'Nothing was changed.' }
    return
}
# The firewall object is much faster than the cmdlets here. It deletes by name, so a rule first gets a name of its own.
$fw = New-Object -ComObject HNetCfg.FwPolicy2
$mine = @($fw.Rules | Where-Object { $_.ApplicationName -and (Split-Path $_.ApplicationName -Leaf) -eq 'corevoy-service.exe' })
$copies = '\\app\\target\\(release|debug|ship)\\corevoy-service\.exe$', '\\scratchpad\\bin-[^\\]+\\corevoy-service\.exe$', '\\AppData\\Local\\Temp\\corevoy-[^\\]+\\corevoy-service\.exe$'
$out = @()
foreach ($r in $mine) {
    $path = $r.ApplicationName
    if ($copies | Where-Object { $path -match $_ }) {
        $r.Name = 'corevoy-delete-' + [guid]::NewGuid()
        $fw.Rules.Remove($r.Name)
        $out += "deleted  $path"
    } else { $out += "kept     $path" }
}
$out | Out-File $log -Encoding utf8
