# Windows 11 / Windows Server 2025 CI. Exercise the real package without
# starting Taskless. Refuse to replace an existing installation or shortcut.
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = 'Stop'
$setup = (Resolve-Path -LiteralPath $Installer).Path
$folder = Join-Path $env:LOCALAPPDATA 'Programs\Taskless'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Taskless.lnk'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Taskless'
$binary = Join-Path $folder 'taskless.exe'
$remove = Join-Path $folder 'Uninstall.exe'
$source = Join-Path (Split-Path $setup) 'release\taskless.exe'
$expected = (Get-FileHash -LiteralPath $source).Hash

function Assert-EmptyInstall {
    foreach ($item in $folder, $shortcut, $uninstall) {
        if (Test-Path -LiteralPath $item) { throw "Unexpected existing item $item" }
    }
}

function Invoke-Silent([string]$File, [bool]$ShouldSucceed = $true) {
    $process = Start-Process -FilePath $File -ArgumentList '/S' -WindowStyle Hidden -Wait -PassThru
    if (($process.ExitCode -eq 0) -ne $ShouldSucceed) { throw "Unexpected exit code $($process.ExitCode) from $File" }
}

Assert-EmptyInstall
try {
    Invoke-Silent $setup
    if ((Get-ItemProperty -LiteralPath $uninstall).InstallLocation -ne $folder) { throw 'Incorrect install path' }
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    if ($link.TargetPath -ne $binary) { throw 'Incorrect Start menu link' }
    foreach ($name in 'LICENSE', 'THIRD-PARTY-NOTICES.md', 'README.md', 'taskless.ico', 'Uninstall.exe') {
        if (!(Test-Path -LiteralPath (Join-Path $folder $name))) { throw "Missing $name" }
    }
    # Keep a read handle open as a stand-in for an in-use executable.
    $lock = [IO.File]::OpenRead($binary)
    try { Invoke-Silent $setup $false } finally { $lock.Dispose() }
    Invoke-Silent $setup
    if ((Get-FileHash -LiteralPath $binary).Hash -ne $expected) { throw 'Installed binary mismatch' }
} finally {
    if (Test-Path -LiteralPath $remove) { Invoke-Silent $remove }
}
Assert-EmptyInstall
Write-Output 'Install, locked-file protection, upgrade and uninstall passed.'
