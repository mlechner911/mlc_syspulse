<#
.SYNOPSIS
    syspulse als lokaler User-Service unter Windows einrichten
    (per-User Scheduled Task, keine Admin-Rechte nötig).

.EXAMPLE
    .\contrib\syspulse-service-windows.ps1 install
    .\contrib\syspulse-service-windows.ps1 start
    .\contrib\syspulse-service-windows.ps1 stop
    .\contrib\syspulse-service-windows.ps1 restart
    .\contrib\syspulse-service-windows.ps1 status
    .\contrib\syspulse-service-windows.ps1 uninstall

.NOTES
    -DryRun zeigt die auszuführenden Kommandos nur an (Dateikopien laufen echt).
    Der Task startet bei der Anmeldung des aktuellen Users (AtLogOn) und
    startet bei Fehlern automatisch neu.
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
$BinSrc    = Join-Path $RepoRoot "target\release\syspulse.exe"
$ConfigFile = Join-Path $env:APPDATA "syspulse\config.toml"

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
        Write-Host "Binary fehlt ($BinSrc) - baue Release..."
        Invoke-Step { cargo build --release --manifest-path (Join-Path $RepoRoot "Cargo.toml") } "cargo build --release"
    }

    New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
    Copy-Item -Force $BinSrc $BinDst
    Write-Host "installiert: $BinDst"

    if (-not (Test-Path $ConfigFile)) {
        Write-Host "keine Config gefunden - fuehre detect aus..."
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
    Write-Host "fertig. Status: .\contrib\syspulse-service-windows.ps1 status"
}

function Start-Service {
    Invoke-Step { Start-ScheduledTask -TaskName $TaskName } "Start-ScheduledTask -TaskName $TaskName"
}

function Stop-Service {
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
        Write-Host "Task '$TaskName' ist nicht installiert."
        return
    }
    Get-ScheduledTask -TaskName $TaskName | Format-List TaskName, State, Description
    Get-ScheduledTaskInfo -TaskName $TaskName | Format-List LastRunTime, LastTaskResult, NextRunTime
}

function Uninstall-Service {
    Stop-Service
    Invoke-Step { Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue } "Unregister-ScheduledTask -TaskName $TaskName"
    Write-Host "Task entfernt. Binary ($BinDst), Config und Datenbank bleiben erhalten."
}

switch ($Action) {
    "install"   { Install-Service }
    "start"     { Start-Service }
    "stop"      { Stop-Service }
    "restart"   { Restart-Service }
    "status"    { Show-Status }
    "uninstall" { Uninstall-Service }
}
