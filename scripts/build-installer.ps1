# Run from Windows PowerShell or pwsh. No global installation of NSIS.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
$previousNsis = $env:NSISDIR

function Test-ReleasePaths([string] $File) {
    $data = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $File).Path)
    foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode)) {
        $text = $encoding.GetString($data)
        if ($text.Contains($env:USERPROFILE) -or $text.Contains($env:USERPROFILE.Replace('\', '/'))) {
            throw "Local profile path found in $File"
        }
    }
}

try {
    $metadata = cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'taskless').version
    if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Expected a numeric Taskless release version' }

    $env:CARGO_ENCODED_RUSTFLAGS = @(
        "--remap-path-prefix=$PWD=."
        "--remap-path-prefix=$env:USERPROFILE\.cargo=cargo"
        "--remap-path-prefix=$env:USERPROFILE\.rustup=rustup"
    ) -join [char]31
    cargo build --release --locked --target-dir target/dist
    if ($LASTEXITCODE) { throw 'Taskless release build failed' }
    Test-ReleasePaths 'target/dist/release/taskless.exe'

    # Standalone x64 compiler and stubs from the MSYS2 UCRT64 repository.
    $package = 'mingw-w64-ucrt-x86_64-nsis-3.12-1-any.pkg.tar.zst'
    $sha = '007e1aec74a8c136a2bb3ee77daa17ea934920787c40f53daf9e21db94625224'
    $tools = New-Item -ItemType Directory -Force -Path 'target/nsis'
    $archive = Join-Path $tools.FullName $package
    if (!(Test-Path -LiteralPath $archive)) {
        Invoke-WebRequest "https://repo.msys2.org/mingw/ucrt64/$package" -OutFile $archive -UseBasicParsing
    }
    if ((Get-FileHash -LiteralPath $archive).Hash -ne $sha) { throw 'NSIS checksum failed' }
    tar.exe -xf $archive -C $tools.FullName
    if ($LASTEXITCODE) { throw 'Cannot extract NSIS. Use a tar build with Zstandard support.' }
    $env:NSISDIR = Join-Path $tools.FullName 'ucrt64/share/nsis'
    & "$tools/ucrt64/bin/makensis.exe" -V2 -WX -INPUTCHARSET UTF8 "-DVERSION=$version" scripts/setup.nsi
    if ($LASTEXITCODE) { throw 'Installer compilation failed' }
    $file = "target/dist/Taskless-Setup-$version-x64.exe"
    Test-ReleasePaths $file
    Get-FileHash -LiteralPath $file
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    $env:NSISDIR = $previousNsis
    Pop-Location
}
