# Installs or updates logutil from the latest release on Windows:
#
#   irm https://raw.githubusercontent.com/s00d/logutil/main/install.ps1 | iex
#
# An installed logutil is updated where it is. A new one goes to %LOCALAPPDATA%\Programs\logutil or to $env:LOGUTIL_DIR.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # the progress bar makes the download many times slower
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    # a 32-bit PowerShell on a 64-bit Windows names the real processor in the first variable
    $processor = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    $target = switch ($processor) {
        'AMD64' { 'x86_64-pc-windows-msvc' }
        'ARM64' { 'aarch64-pc-windows-msvc' }
        'x86' { 'i686-pc-windows-msvc' }
        default { throw "logutil: no ready file for $processor, build it: cargo install --git https://github.com/s00d/logutil" }
    }

    $old = Get-Command logutil.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $dir = if ($env:LOGUTIL_DIR) { $env:LOGUTIL_DIR } elseif ($old) { Split-Path $old.Source } else { Join-Path $env:LOCALAPPDATA 'Programs\logutil' }
    $file = Join-Path $dir 'logutil.exe'
    $new = Join-Path $dir 'logutil-new.exe'
    $was = if (Test-Path $file) { & $file --version }

    New-Item -ItemType Directory -Force $dir | Out-Null
    Invoke-WebRequest -UseBasicParsing "https://github.com/s00d/logutil/releases/latest/download/logutil-$target.exe" -OutFile $new
    $now = & $new --version
    if (-not $now) { throw "logutil: $new does not run on this system, build it: cargo install --git https://github.com/s00d/logutil" }
    # a running program cannot be overwritten, but it can be renamed
    if (Test-Path $file) { Move-Item $file (Join-Path $dir 'logutil-old.exe') -Force }
    Move-Item $new $file

    if (-not $was) { "$now is installed: $file" } elseif ($was -eq $now) { "$now is already the latest: $file" } else { "$was is replaced with ${now}: $file" }

    if (($env:Path -split ';') -notcontains $dir) {
        # read and written as it is, with the %VARIABLES% of other programs
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
        $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        if (($path -split ';') -notcontains $dir) {
            $key.SetValue('Path', ((@($path.TrimEnd(';'), $dir) -ne '') -join ';'), 'ExpandString')
            # removing a variable that is not there tells Windows that the variables have changed
            [Environment]::SetEnvironmentVariable('LOGUTIL_INSTALL', $null, 'User')
        }
        $key.Close()
        $env:Path += ";$dir"
        "$dir is added to PATH"
    }
}
