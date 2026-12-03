# Build and package the native Windows x64 reader.
param([string]$Version, [switch]$SkipBuild, [switch]$ReplacePackage)
. (Join-Path $PSScriptRoot 'common.ps1')
$Version = Resolve-ReleaseVersion $Version
$exe = Get-ReleaseExecutable -SkipBuild:$SkipBuild
$name = "NeumoReader_${Version}_x64-portable"
$output = Assert-WorkspacePath (Join-Path $script:ProjectRoot 'target/release/portable')
$zip = Assert-WorkspacePath (Join-Path $output "$name.zip")
if ((Test-Path -LiteralPath $zip) -and -not $ReplacePackage) { throw "Output already exists: $zip. Pass -ReplacePackage to overwrite it." }
# Fresh staging avoids deleting an old portable folder containing user data.
$stage = Assert-WorkspacePath (Join-Path $script:ProjectRoot ('target/package-stage/' + [guid]::NewGuid().ToString('N')))
$dir = Assert-WorkspacePath (Join-Path $stage $name)
New-Item -ItemType Directory -Path $dir -Force | Out-Null
New-Item -ItemType Directory -Path $output -Force | Out-Null
Copy-Item -LiteralPath $exe -Destination (Join-Path $dir 'neumo-reader.exe')
foreach ($notice in 'LICENSE', 'NOTICE.md', 'OFL-STIX.txt') {
    Copy-Item -LiteralPath (Join-Path $script:ProjectRoot $notice) -Destination $dir
}
[IO.File]::WriteAllText((Join-Path $dir 'portable.flag'), "Portable mode: settings and reading data are stored in the adjacent data folder.`r`n", [Text.Encoding]::ASCII)
$readme = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'README-portable.txt'), [Text.Encoding]::UTF8)
[IO.File]::WriteAllText((Join-Path $dir 'README-portable.txt'), ($readme -replace '\r?\n', "`r`n"), [Text.UTF8Encoding]::new($true))
Compress-Archive -LiteralPath $dir -DestinationPath $zip -CompressionLevel Optimal -Force:$ReplacePackage
Write-Output "Portable package: $zip"
