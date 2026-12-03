# Shared helpers for native Windows packaging. Compatible with Windows PowerShell 5.1.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$script:ProjectRoot = [IO.Path]::GetFullPath((Split-Path $PSScriptRoot -Parent))
$script:TargetTriple = 'x86_64-pc-windows-msvc'

function Get-ProjectVersion {
    $manifest = [IO.File]::ReadAllText((Join-Path $script:ProjectRoot 'Cargo.toml'), [Text.Encoding]::UTF8)
    $package = [regex]::Match($manifest, '(?ms)^\[package\]\s*\r?\n(?<body>.*?)(?=^\[|\z)')
    $match = [regex]::Match($package.Groups['body'].Value, '(?m)^version\s*=\s*"(?<version>[^"]+)"')
    if (-not $match.Success) { throw 'Cannot read [package].version from Cargo.toml.' }
    return $match.Groups['version'].Value
}

function Resolve-ReleaseVersion([string]$Requested) {
    $version = Get-ProjectVersion
    if ($Requested) {
        $Requested = $Requested -replace '^v', ''
        if ($Requested -cne $version) { throw "Requested version $Requested differs from Cargo.toml version $version." }
    }
    if ($version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?$') {
        throw "Unsupported release version: $version"
    }
    $lock = [IO.File]::ReadAllText((Join-Path $script:ProjectRoot 'Cargo.lock'), [Text.Encoding]::UTF8)
    $entry = [regex]::Match($lock, '(?ms)^\[\[package\]\]\r?\nname = "neumo-reader"\r?\nversion = "(?<version>[^"]+)"')
    if (-not $entry.Success -or $entry.Groups['version'].Value -cne $version) {
        throw 'Cargo.lock package version differs from Cargo.toml. Run scripts/set-version.ps1 first.'
    }
    return $version
}

function Assert-WorkspacePath([string]$Path) {
    $full = [IO.Path]::GetFullPath($Path)
    if (-not $full.StartsWith($script:ProjectRoot + [IO.Path]::DirectorySeparatorChar, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Path must stay inside this workspace: $full"
    }
    $cursor = $full
    while ($cursor) {
        if (Test-Path -LiteralPath $cursor) {
            $item = Get-Item -LiteralPath $cursor -Force
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Linked paths are not allowed: $cursor" }
        }
        $cursor = Split-Path $cursor -Parent
    }
    return $full
}

function Get-ReleaseExecutable([switch]$SkipBuild) {
    $targetDir = Assert-WorkspacePath (Join-Path $script:ProjectRoot 'target')
    if (-not $SkipBuild) {
        if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { throw 'Install stable Rust and the MSVC C++ build tools first.' }
        Push-Location $script:ProjectRoot
        try {
            & cargo build --release --locked --target $script:TargetTriple --target-dir $targetDir
            if ($LASTEXITCODE -ne 0) { throw "Cargo build failed ($LASTEXITCODE)." }
        } finally { Pop-Location }
    }
    $exe = Assert-WorkspacePath (Join-Path $targetDir "$script:TargetTriple/release/neumo-reader.exe")
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Release executable not found: $exe" }
    $bytes = [IO.File]::ReadAllBytes($exe)
    if ($bytes.Length -lt 64 -or $bytes[0] -ne 77 -or $bytes[1] -ne 90) { throw "Not a Windows executable: $exe" }
    $pe = [BitConverter]::ToInt32($bytes, 60)
    if ($pe -lt 64 -or $pe + 6 -gt $bytes.Length -or [BitConverter]::ToUInt32($bytes, $pe) -ne 17744 -or [BitConverter]::ToUInt16($bytes, $pe + 4) -ne 34404) {
        throw 'Packaging requires a Windows x64 PE executable.'
    }
    return $exe
}
