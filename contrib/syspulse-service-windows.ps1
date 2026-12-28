<#
.SYNOPSIS
    Set up syspulse as a local user service on Windows
    (per-user Scheduled Task, no admin rights needed).

.EXAMPLE
    .\contrib\syspulse-service-windows.ps1 install
    .\contrib\syspulse-service-windows.ps1 start
    .\contrib\syspulse-service-windows.ps1 stop
    .\contrib\syspulse-service-windows.ps1 restart
    .\contrib\syspulse-service-windows.ps1 status
    .\contrib\syspulse-service-windows.ps1 uninstall

.NOTES
    -DryRun only prints the commands to run (file copies still happen).
    The task starts at logon of the current user (AtLogOn) and
    restarts automatically on errors.
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet("install", "start", "stop", "restart", "status", "uninstall")]
    [string]$Action = "install",

    [switch]$DryRun
)

$ErrorActionPreference = "Stop"

$RepoRoot  = Split-Path -Parent $PSScriptRoot
$TaskName  = "syspulse"
$BinDir    = Join-Path $HOME ".local\bin"
$BinDst    = Join-Path $BinDir "syspulse.exe"
# In a release archive the binary lies next to contrib\, in the repo under target\.
$BinSrc    = Join-Path $RepoRoot "syspulse.exe"
if (-not (Test-Path $BinSrc)) { $BinSrc = Join-Path $RepoRoot "target\release\syspulse.exe" }
$ConfigFile = Join-Path $env:APPDATA "syspulse\config\config.toml"

function Invoke-Step {
    param(
        [Parameter(Mandatory = $true)][scriptblock]$Block,
        [Parameter(Mandatory = $true)][string]$Description
    )
    if ($DryRun) {
        Write-Host "+ $Description"
    } else {
        & $Block
    }
}

function Test-Task {
    return $null -ne (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue)
}

function Install-Service {
    if (-not (Test-Path $BinSrc)) {
        Write-Host "binary missing ($BinSrc) - building release..."
        Invoke-Step { cargo build --release --manifest-path (Join-Path $RepoRoot "Cargo.toml") } "cargo build --release"
    }

    # Windows does not overwrite a running program.
    if (Test-Task) { Stop-Service }
    New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
    Copy-Item -Force $BinSrc $BinDst
    Write-Host "installed: $BinDst"

    if (-not (Test-Path $ConfigFile)) {
        Write-Host "no config found - running detect..."
        & $BinDst detect | Out-Null
    }

    $taskAction    = New-ScheduledTaskAction -Execute $BinDst -Argument "daemon"
    $taskTrigger   = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
    $principal     = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive
    $settings      = New-ScheduledTaskSettingsSet -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) `
                       -StartWhenAvailable -ExecutionTimeLimit 0
    $description   = "syspulse System-Monitoring Daemon (User-Service)"

    Invoke-Step {
        Register-ScheduledTask -TaskName $TaskName -Action $taskAction -Trigger $taskTrigger `
            -Principal $principal -Settings $settings -Description $description -Force | Out-Null
    } "Register-ScheduledTask -TaskName $TaskName (AtLogOn, User: $env:USERNAME)"

    Invoke-Step { Start-ScheduledTask -TaskName $TaskName } "Start-ScheduledTask -TaskName $TaskName"
    Write-Host "done. Status: .\contrib\syspulse-service-windows.ps1 status"
}

function Start-Service {
    Invoke-Step { Start-ScheduledTask -TaskName $TaskName } "Start-ScheduledTask -TaskName $TaskName"
}

function Stop-Service {
    # Ending the task kills the daemon, which would lose up to 10 minutes of
    # measurements, so let it save its data and exit first.
    if (Test-Path $BinDst) {
        Invoke-Step {
            & $BinDst stop
            if ($LASTEXITCODE -ne 0) {
                Write-Warning "the daemon did not confirm that its data is saved"
            }
        } "$BinDst stop"
    }
    Invoke-Step { Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue } "Stop-ScheduledTask -TaskName $TaskName"
}

function Restart-Service {
    Stop-Service
    Start-Service
}

function Show-Status {
    if ($DryRun) {
        Write-Host "+ Get-ScheduledTask -TaskName $TaskName | Get-ScheduledTaskInfo"
        return
    }
    if (-not (Test-Task)) {
        Write-Host "Task '$TaskName' is not installed."
        return
    }
    Get-ScheduledTask -TaskName $TaskName | Format-List TaskName, State, Description
    Get-ScheduledTaskInfo -TaskName $TaskName | Format-List LastRunTime, LastTaskResult, NextRunTime
}

function Uninstall-Service {
    Stop-Service
    Invoke-Step { Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue } "Unregister-ScheduledTask -TaskName $TaskName"
    Write-Host "Task removed. Binary ($BinDst), config and database are kept."
}

switch ($Action) {
    "install"   { Install-Service }
    "start"     { Start-Service }
    "stop"      { Stop-Service }
    "restart"   { Restart-Service }
    "status"    { Show-Status }
    "uninstall" { Uninstall-Service }
}
