# Exercises the embedded PowerShell with a simulated service, DISM and firewall.
# Never launch an elevated process or touch the host configuration in this test.
$ErrorActionPreference = 'Stop'
$source = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '../src/windows_ssh.ps1')
[void][scriptblock]::Create($source)
$start = $source.IndexOf('$identity =')
$end = $source.IndexOf('$ruleName =')
if ($start -lt 0 -or $end -lt $start) { throw 'Provisioning script changed' }
$body = $source.Substring(0, $start) + $source.Substring($end)
$testProvision = [scriptblock]::Create(($body -replace '\bexit (\d+)', 'return $1'))
function Get-Service {
    if (!$fixture.installed) { return }
    $item = [pscustomobject]@{ Status = $fixture.status }
    $item | Add-Member ScriptMethod WaitForStatus { }
    return $item
}
function Get-WindowsCapability { return @{ State = 'NotPresent' } }
function Add-WindowsCapability {
    $fixture.installed = $true
    return @{ RestartNeeded = $fixture.restart }
}
function Get-NetFirewallRule {
    if ($fixture.rule -eq 'absent') { return }
    if ($fixture.rule -eq 'fresh' -and !$fixture.installed) { return }
    return @{ Enabled = ($fixture.rule -ne 'disabled'); Action = 'Allow'; Direction = 'Inbound' }
}
function Set-NetFirewallRule { param($Name, $RemoteAddress) $fixture.changed = $RemoteAddress }
function New-NetFirewallRule { param($Name, $RemoteAddress) $fixture.changed = $RemoteAddress }
function Set-Service { $fixture.enabled = $true }
function Start-Service {
    if ($fixture.fail) { throw 'mock service error' }
    $fixture.status = 'Running'
}
function Start-Process { throw 'Unexpected request to elevate' }
$env:PAGACODE_SSH_ADDRESS = 'LocalSubnet'
$env:PAGACODE_SSH_MODE = 'enable'
foreach ($case in @('fresh','absent','existing','disabled','restart','fail')) {
    $fixture = @{
        installed = $case -in @('existing','disabled','fail')
        status = 'Stopped'; rule = $case; restart = $case -eq 'restart'
        fail = $case -eq 'fail'; changed = $null; enabled = $false
    }
    $expected = switch ($case) { 'restart' {3} 'disabled' {5} 'fail' {6} default {0} }
    $output = @(& $testProvision)
    if ($output[-1] -ne $expected) { throw "Unexpected result for $case ($output)" }
    if ($case -in @('disabled','restart') -and $fixture.enabled) { throw 'Service changed unexpectedly' }
    if ($case -in @('fresh','absent') -and $fixture.changed -ne 'LocalSubnet') { throw 'Incorrect scope' }
    if ($case -in @('existing','disabled') -and $fixture.changed) { throw 'Changed an existing rule' }
    if ($expected -eq 0 -and $fixture.status -ne 'Running') { throw 'Service did not start' }
    Write-Output "Mock provisioning passed: $case"
}
