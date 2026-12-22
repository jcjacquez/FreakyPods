#Requires -RunAsAdministrator
# Signs the built driver with a throwaway test certificate and installs it.
#
# What it changes on this PC (uninstall.ps1 undoes all of it):
#   - trusts a new self-signed certificate, "FreakyPods test signing". Its
#     private key is deleted right after signing, so nothing else can ever be
#     signed with it.
#   - adds the driver to Windows' driver store and attaches it to paired AirPods.
#
# Windows only loads test-signed drivers in test mode. This script does not turn
# that on; it stops and tells you if it is off.
$ErrorActionPreference = 'Stop'
$subject = 'CN=FreakyPods test signing'
$out = Join-Path (Split-Path $PSScriptRoot) 'target\driver'
$wdk = Join-Path (Split-Path $PSScriptRoot) '.wdk\c'
$pkg = Join-Path $out 'package'

if (-not (Test-Path "$out\freakypods.sys")) { throw 'Build the driver first: driver\build.ps1' }
$options = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control').SystemStartOptions
if ($options -notmatch 'TESTSIGNING') {
    throw 'Test mode is off, so Windows would refuse this driver. See "Installing the driver" in README.md.'
}
$signtool = Get-ChildItem (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.*\x64\signtool.exe') |
    Sort-Object FullName | Select-Object -Last 1
if (-not $signtool) { throw 'signtool.exe not found (Windows SDK)' }

# Start from a clean slate: an older copy may be installed or trusted.
& "$PSScriptRoot\uninstall.ps1" -Quiet

if (Test-Path $pkg) { Remove-Item $pkg -Recurse -Force }
New-Item -ItemType Directory $pkg | Out-Null
Copy-Item "$out\freakypods.sys", "$out\freakypods.inf" $pkg

$cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject -KeyExportPolicy NonExportable `
    -CertStoreLocation Cert:\LocalMachine\My -NotAfter (Get-Date).AddYears(5)
try {
    & $signtool sign /q /sm /s My /sha1 $cert.Thumbprint /fd SHA256 "$pkg\freakypods.sys"
    if ($LASTEXITCODE) { throw 'signing the driver failed' }
    & (Get-ChildItem "$wdk\bin\*\x86\Inf2Cat.exe" | Select-Object -Last 1) "/driver:$pkg" /os:10_X64
    if ($LASTEXITCODE) { throw 'creating the catalog failed' }
    & $signtool sign /q /sm /s My /sha1 $cert.Thumbprint /fd SHA256 "$pkg\freakypods.cat"
    if ($LASTEXITCODE) { throw 'signing the catalog failed' }
    $public = "$pkg\freakypods.cer"
    Export-Certificate -Cert $cert -FilePath $public | Out-Null
} finally {
    Remove-Item "Cert:\LocalMachine\My\$($cert.Thumbprint)" -DeleteKey
}
Import-Certificate $public -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
Import-Certificate $public -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null

pnputil /add-driver "$pkg\freakypods.inf" /install
# 259: nothing needed updating; 3010: installed, restart needed.
if ($LASTEXITCODE -notin 0, 259, 3010) { throw "pnputil failed ($LASTEXITCODE)" }
if ($LASTEXITCODE -eq 3010) { Write-Host 'Restart Windows to finish.' }

Get-PnpDevice | Where-Object InstanceId -match '^BTHENUM\\\{74ec2172' |
    Format-Table Status, Problem, FriendlyName -AutoSize
Write-Host 'Done. Connect your AirPods to this PC and start FreakyPods.'
