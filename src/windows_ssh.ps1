# Embedded in pagacode.exe. No user-supplied command or script is accepted.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$service = Get-Service -Name sshd -ErrorAction SilentlyContinue
if ($env:PAGACODE_SSH_MODE -eq 'status') {
    if ($service) { Write-Output "sshd: $($service.Status)" }
    else { Write-Output 'sshd: not installed' }
    exit 0
}
if ($env:PAGACODE_SSH_MODE -ne 'enable') { exit 1 }
$scope = $env:PAGACODE_SSH_ADDRESS
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (!$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    try {
        $arguments = @('ssh', 'enable')
        if ($scope -ne 'LocalSubnet') { $arguments += @('--allow-from', $scope) }
        $child = Start-Process -FilePath $env:PAGACODE_SSH_EXE -ArgumentList $arguments -Verb RunAs -Wait -PassThru
        exit $child.ExitCode
    } catch { exit 2 }
}

$ruleName = 'OpenSSH-Server-In-TCP'
try {
    $prior = Get-NetFirewallRule -Name $ruleName -ErrorAction SilentlyContinue
    if ($prior -and ($prior.Enabled -ne 'True' -or $prior.Action -ne 'Allow' -or $prior.Direction -ne 'Inbound')) { exit 5 }
} catch { exit 5 }
if (!$service) {
    try {
        $name = 'OpenSSH.Server~~~~0.0.1.0'
        $capability = Get-WindowsCapability -Online -Name $name
        if ($capability.State -eq 'NotPresent') {
            $result = Add-WindowsCapability -Online -Name $name
            if ($result.RestartNeeded) { exit 3 }
        } elseif ($capability.State -eq 'InstallPending') { exit 3 }
        $service = Get-Service -Name sshd
    } catch { exit 4 }
}
try {
    if (!$prior) {
        $fresh = Get-NetFirewallRule -Name $ruleName -ErrorAction SilentlyContinue
        if ($fresh) {
            # The optional feature normally creates this rule itself.
            Set-NetFirewallRule -Name $ruleName -RemoteAddress $scope | Out-Null
        } else {
            New-NetFirewallRule -Name $ruleName -DisplayName 'OpenSSH Server (sshd)' -Enabled True -Direction Inbound -Protocol TCP -Action Allow -LocalPort 22 -RemoteAddress $scope -Service sshd | Out-Null
        }
    } else { Write-Output 'Existing firewall rule retained. Its scope is unchanged.' }
} catch { exit 5 }
try {
    Set-Service -Name sshd -StartupType Automatic
    if ($service.Status -ne 'Running') { Start-Service -Name sshd }
    $service = Get-Service -Name sshd
    $service.WaitForStatus('Running', [TimeSpan]::FromSeconds(15))
    if ($service.Status -ne 'Running') { exit 6 }
} catch { exit 6 }
exit 0
