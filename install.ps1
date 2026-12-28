<#
.SYNOPSIS
    Installs syspulse for the current user on Windows, without admin rights.

.EXAMPLE
    irm https://github.com/mlechner911/mlc_syspulse/releases/latest/download/install.ps1 | iex

.NOTES
    Env:
      SYSPULSE_SERVICE=1     also set up the daemon as a scheduled task
      SYSPULSE_VERSION       e.g. 0.2.0 (default: latest release)
      SYSPULSE_INSTALL_DIR   default: ~\.local\bin (always used with SYSPULSE_SERVICE)
      SYSPULSE_BASE_URL      download from somewhere else
#>
function Install-Syspulse {
    $ErrorActionPreference = "Stop"
    $ProgressPreference = "SilentlyContinue"   # the progress bar slows downloads down a lot
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $repo = "https://github.com/mlechner911/mlc_syspulse"
    if (-not [Environment]::Is64BitOperatingSystem) { throw "syspulse needs 64-bit Windows" }
    $name = "syspulse-windows-x64"
    if ($env:SYSPULSE_BASE_URL) { $base = $env:SYSPULSE_BASE_URL }
    elseif ($env:SYSPULSE_VERSION) { $base = "$repo/releases/download/v$($env:SYSPULSE_VERSION.TrimStart('v'))" }
    else { $base = "$repo/releases/latest/download" }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("syspulse-" + [Guid]::NewGuid())
    New-Item -ItemType Directory $tmp | Out-Null
    try {
        Write-Host "downloading $name ..."
        $zip = Join-Path $tmp "$name.zip"
        $sums = Join-Path $tmp "SHA256SUMS"
        Invoke-WebRequest -UseBasicParsing "$base/$name.zip" -OutFile $zip
        Invoke-WebRequest -UseBasicParsing "$base/SHA256SUMS" -OutFile $sums
        $line = Get-Content $sums | Where-Object { $_ -match "^([0-9a-f]{64}) [ *]$([regex]::Escape($name))\.zip$" }
        if (-not $line) { throw "no checksum for $name.zip" }
        if ((Get-FileHash -Algorithm SHA256 $zip).Hash -ne ($line -split " ")[0]) { throw "checksum of $name.zip does not match" }
        Expand-Archive $zip $tmp
        $exe = Join-Path $tmp "$name\syspulse.exe"
        & $exe --version | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "the binary does not run on this machine" }

        if ($env:SYSPULSE_SERVICE -eq "1") {
            & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $tmp "$name\contrib\syspulse-service-windows.ps1") install
            if ($LASTEXITCODE -ne 0) { throw "setting up the service failed" }
            return
        }

        $dir = if ($env:SYSPULSE_INSTALL_DIR) { $env:SYSPULSE_INSTALL_DIR } else { Join-Path $HOME ".local\bin" }
        New-Item -ItemType Directory -Force $dir | Out-Null
        $dst = Join-Path $dir "syspulse.exe"
        # Windows does not overwrite a running program, but it can be renamed.
        if (Test-Path $dst) {
            Move-Item -Force $dst "$dst.old"
            Write-Host "If the daemon is running, restart it now."
        }
        Copy-Item $exe $dst
        Remove-Item -Force "$dst.old" -ErrorAction SilentlyContinue
        Write-Host "installed: $dst ($(& $dst --version))"
        if (($env:PATH -split ";") -notcontains $dir) { Write-Host "note: $dir is not in your PATH" }
        Write-Host "Try: $dst now --pretty"
    } finally {
        Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    }
}

Install-Syspulse
