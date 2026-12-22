#Requires -RunAsAdministrator
# Removes the FreakyPods driver and the certificate that install.ps1 trusted.
# Test mode stays as it is; turn it off with: bcdedit /set testsigning off
param([switch]$Quiet)
$ErrorActionPreference = 'Stop'

Get-WindowsDriver -Online | Where-Object { (Split-Path $_.OriginalFileName -Leaf) -eq 'freakypods.inf' } | ForEach-Object {
    pnputil /delete-driver $_.Driver /uninstall /force
    if ($LASTEXITCODE -notin 0, 3010) { throw "could not remove $($_.Driver) ($LASTEXITCODE)" }
}
foreach ($store in 'My', 'Root', 'TrustedPublisher') {
    Get-ChildItem "Cert:\LocalMachine\$store" | Where-Object Subject -eq 'CN=FreakyPods test signing' | Remove-Item
}
if (-not $Quiet) { Write-Host 'FreakyPods driver removed.' }
