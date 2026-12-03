# Build and package the native reader with Unicode NSIS 3.
param([string]$Version, [switch]$SkipBuild, [string]$MakeNsis)
. (Join-Path $PSScriptRoot 'common.ps1')
$Version = Resolve-ReleaseVersion $Version
$exe = Get-ReleaseExecutable -SkipBuild:$SkipBuild
if (-not $MakeNsis) {
    $cmd = Get-Command makensis -ErrorAction SilentlyContinue
    if ($cmd) { $MakeNsis = $cmd.Source }
    else {
        foreach ($base in @(${env:ProgramFiles(x86)}, $env:ProgramFiles)) {
            if ($base) {
                $candidate = Join-Path $base 'NSIS/makensis.exe'
                if (Test-Path -LiteralPath $candidate -PathType Leaf) { $MakeNsis = $candidate; break }
            }
        }
    }
}
if (-not $MakeNsis -or -not (Test-Path -LiteralPath $MakeNsis -PathType Leaf)) {
    throw 'NSIS 3 makensis.exe was not found. Install NSIS, or pass -MakeNsis with its full path.'
}
$output = Assert-WorkspacePath (Join-Path $script:ProjectRoot 'target/release/bundle/nsis')
$setup = Assert-WorkspacePath (Join-Path $output "NeumoReader_${Version}_x64-setup.exe")
if (Test-Path -LiteralPath $setup) { throw "Output already exists: $setup. Keep or rename it before packaging again." }
New-Item -ItemType Directory -Path $output -Force | Out-Null
$fileVersion = ($Version -split '-')[0] + '.0'
& $MakeNsis /INPUTCHARSET UTF8 /V3 "/DAPP_VERSION=$Version" "/DFILE_VERSION=$fileVersion" "/DAPP_EXE=$exe" "/DLICENSE_DIR=$script:ProjectRoot" "/DAPP_ICON=$(Join-Path $script:ProjectRoot 'icons/icon.ico')" "/DOUTPUT_FILE=$setup" (Join-Path $PSScriptRoot 'installer.nsi')
if ($LASTEXITCODE -ne 0) { throw "NSIS compilation failed ($LASTEXITCODE)." }
if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw 'NSIS did not produce the expected installer.' }
Write-Output "Installer package: $setup"
