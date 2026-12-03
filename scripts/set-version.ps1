# Synchronize the native Cargo package version. -Check never writes files.
param([Parameter(Mandatory = $true, Position = 0)][string]$Version, [switch]$Check)
. (Join-Path $PSScriptRoot 'common.ps1')
$Version = $Version -replace '^v', ''
if ($Version -notmatch '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?$') { throw 'Usage: ./scripts/set-version.ps1 -Version 0.5.1 [-Check]' }
if ($Check) {
    $null = Resolve-ReleaseVersion $Version
    Write-Output "Cargo.toml and Cargo.lock match version $Version."
    return
}
$manifestPath = Assert-WorkspacePath (Join-Path $script:ProjectRoot 'Cargo.toml')
$lockPath = Assert-WorkspacePath (Join-Path $script:ProjectRoot 'Cargo.lock')
$manifest = [IO.File]::ReadAllText($manifestPath, [Text.Encoding]::UTF8)
$lock = [IO.File]::ReadAllText($lockPath, [Text.Encoding]::UTF8)
$manifestPattern = '(?ms)(^\[package\]\s*\r?\n(?:(?!^\[).)*?^version\s*=\s*")[^"]+(".*?$)'
$lockPattern = '(?m)(^name = "neumo-reader"\r?\nversion = ")[^"]+(")'
if ([regex]::Matches($manifest, $manifestPattern).Count -ne 1 -or [regex]::Matches($lock, $lockPattern).Count -ne 1) { throw 'Expected exactly one neumo-reader package version in Cargo.toml and Cargo.lock.' }
# Validate both inputs before either write; preserve all other manifest/lock content.
$replacement = '${1}' + $Version + '${2}'
$newManifest = [regex]::Replace($manifest, $manifestPattern, $replacement)
$newLock = [regex]::Replace($lock, $lockPattern, $replacement)
$encoding = [Text.UTF8Encoding]::new($false)
if ($newManifest -cne $manifest) { [IO.File]::WriteAllText($manifestPath, $newManifest, $encoding) }
if ($newLock -cne $lock) { [IO.File]::WriteAllText($lockPath, $newLock, $encoding) }
Write-Output "Cargo.toml and Cargo.lock updated to $Version. Commit both files before tagging v$Version."
