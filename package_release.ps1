param(
    [string]$Version = "0.3.1",
    [string]$Binary = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

$dist = Join-Path $root "dist"
$stageParent = Join-Path $dist "_stage"
$folderName = "mikeyomi-windows-x64"
$stage = Join-Path $stageParent $folderName

function Require-Path([string]$relative, [string]$kind = "any") {
    $full = Join-Path $root $relative
    if ($kind -eq "dir" -and -not (Test-Path $full -PathType Container)) {
        throw "Missing required directory: $relative"
    }
    if ($kind -eq "file" -and -not (Test-Path $full -PathType Leaf)) {
        throw "Missing required file: $relative"
    }
    if ($kind -eq "any" -and -not (Test-Path $full)) {
        throw "Missing required path: $relative"
    }
    return $full
}

Require-Path "bridge\jre\bin\java.exe" "file" | Out-Null
Require-Path "bridge\suwayomi\Suwayomi-Server-v2.4.2373.jar" "file" | Out-Null
Require-Path "bridge\classes" "dir" | Out-Null
Require-Path "bridge\libs" "dir" | Out-Null
Require-Path "bridge\suwayomi-classes" "dir" | Out-Null
Require-Path "bridge\suwayomi-overlay-classes" "dir" | Out-Null
Require-Path "models\detection\detector-v4-s_int8.onnx" "file" | Out-Null
Require-Path "models\inpainting\aot.onnx" "file" | Out-Null
Require-Path "models\ocr" "dir" | Out-Null
Require-Path "translate-runtime\DirectML.dll" "file" | Out-Null
Require-Path "translate-runtime\dxcompiler.dll" "file" | Out-Null
Require-Path "translate-runtime\dxil.dll" "file" | Out-Null
Require-Path "translate-runtime\webgpu_dawn.dll" "file" | Out-Null

$env:PATH = (Join-Path $env:USERPROFILE ".cargo\bin") + ";" + $env:PATH
$mingw = Join-Path $env:LOCALAPPDATA "mikeyomi-tools\mingw64\bin"
if (Test-Path (Join-Path $mingw "as.exe")) {
    $env:PATH = $mingw + ";" + $env:PATH
}

if (-not $SkipBuild) {
    $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    if (-not (Test-Path $cargo)) {
        $cmd = Get-Command cargo -ErrorAction SilentlyContinue
        if ($null -eq $cmd) { throw "cargo not found; install Rust or use -SkipBuild with a built target/release/mikeyomi.exe" }
        $cargo = $cmd.Source
    }
    $toolchainArgs = @()
    $toolchains = & rustup toolchain list 2>$null
    if ($LASTEXITCODE -eq 0 -and ($toolchains -match "stable-x86_64-pc-windows-gnu")) {
        $toolchainArgs = @("+stable-x86_64-pc-windows-gnu")
    }
    Write-Host "Building release with cargo..."
    & $cargo @toolchainArgs build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed with exit code $LASTEXITCODE" }
}

$builtExe = if ($Binary) {
    if ([System.IO.Path]::IsPathRooted($Binary)) { $Binary } else { Join-Path $root $Binary }
} else {
    Join-Path $root "target\release\mikeyomi.exe"
}
if (-not (Test-Path $builtExe -PathType Leaf)) {
    throw "Missing built executable: $builtExe (run without -SkipBuild or pass -Binary)"
}

if (Test-Path $stageParent) { Remove-Item -Recurse -Force $stageParent }
New-Item -ItemType Directory -Path $stage | Out-Null
New-Item -ItemType Directory -Path (Join-Path $stage "bridge") | Out-Null

Write-Host "Copying files..."
Copy-Item -LiteralPath $builtExe -Destination (Join-Path $stage "mikeyomi.exe")
Copy-Item -LiteralPath (Join-Path $root "run.cmd") -Destination $stage
Copy-Item -LiteralPath (Join-Path $root "models") -Destination (Join-Path $stage "models") -Recurse
Get-ChildItem -LiteralPath (Join-Path $root "translate-runtime") -Filter "*.dll" -File | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination $stage
}
foreach ($doc in @("README.md", "README.en.md", "RELEASE_NOTES.md", "KURULUM.md", "KURULUM.en.md", "LICENSE", "THIRD_PARTY_NOTICES.md", "PAYLASIM.md")) {
    $docPath = Join-Path $root $doc
    if (Test-Path $docPath) { Copy-Item -LiteralPath $docPath -Destination $stage }
}
$stamp = Get-Date -Format "yyyy-MM-dd HH:mm:ss"
Set-Content -Path (Join-Path $stage "VERSION.txt") -Encoding UTF8 -Value @(
    "mikeyomi $Version",
    "Built: $stamp",
    "Platform: Windows x64"
)

$bridgeOut = Join-Path $stage "bridge"
foreach ($dir in @("classes", "libs", "jre", "suwayomi-classes", "suwayomi-overlay-classes")) {
    Copy-Item -LiteralPath (Join-Path $root "bridge\$dir") -Destination (Join-Path $bridgeOut $dir) -Recurse
}
$suwayomiOut = Join-Path $bridgeOut "suwayomi"
New-Item -ItemType Directory -Path $suwayomiOut | Out-Null
Copy-Item -LiteralPath (Join-Path $root "bridge\suwayomi\Suwayomi-Server-v2.4.2373.jar") -Destination $suwayomiOut
$suwayomiLibs = Join-Path $root "bridge\suwayomi\libs"
if (Test-Path $suwayomiLibs) {
    Copy-Item -LiteralPath $suwayomiLibs -Destination (Join-Path $suwayomiOut "libs") -Recurse
}
# run.cmd opens the bundled "library" folder; keep it present in the ZIP (files inside are ignored by the scanner).
$libraryStub = Join-Path $stage "library"
New-Item -ItemType Directory -Path $libraryStub | Out-Null
Set-Content -Path (Join-Path $libraryStub "OKUBENI.txt") -Encoding UTF8 -Value @(
    "Yerel manga klasorlerinizi buraya koyabilirsiniz / Put your local manga folders here.",
    "Ornek: library\Manga Adi\Bolum 1\001.jpg veya library\Manga Adi\Bolum 1.cbz"
)

$zipPath = Join-Path $dist ("mikeyomi-windows-x64-" + $Version + ".zip")
if (Test-Path $zipPath) { Remove-Item -Force $zipPath }

Write-Host "Creating ZIP (this can take a minute for the bundled JRE)..."
Add-Type -AssemblyName System.IO.Compression.FileSystem
[System.IO.Compression.ZipFile]::CreateFromDirectory(
    $stageParent,
    $zipPath,
    [System.IO.Compression.CompressionLevel]::Optimal,
    $false
)

$hash = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
$sumPath = Join-Path $dist ("mikeyomi-windows-x64-" + $Version + "-SHA256SUMS.txt")
Set-Content -Path $sumPath -Encoding ASCII -Value ($hash + "  " + (Split-Path $zipPath -Leaf))

Remove-Item -Recurse -Force $stageParent

$sizeMb = [math]::Round((Get-Item $zipPath).Length / 1MB, 1)
Write-Host ""
Write-Host "Release package ready:"
Write-Host "  ZIP   : $zipPath ($sizeMb MB)"
Write-Host "  SHA256: $hash"
Write-Host "  SUMS  : $sumPath"
Write-Host ""
Write-Host "Next: create a GitHub Release (tag v$Version) and upload both files."
