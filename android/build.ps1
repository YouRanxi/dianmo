# Build mdrs.apk without Gradle.
#
#   .\android\build.ps1                 # reuse the existing libmdrs.so
#   .\android\build.ps1 -Rust           # rebuild the native library first
#   .\android\build.ps1 -Rust -AllAbis  # also ship x86_64 (emulators)
#
# Needs: JDK 17, Android SDK build-tools + platform android-34, and (for -Rust)
# the NDK plus the aarch64-linux-android rust target.

param(
    # The bundled libmdrs.so carries the version string; skipping a rebuild left
    # the About panel showing an old version. Rebuild unless told otherwise.
    [switch]$NoRust,
    [switch]$AllAbis,
    [string]$VersionName = "0.3.0-mobile",
    [int]$VersionCode = 3
)

# keep the packaged web assets in step with frontend/ so a release can never
# ship a stale UI (this used to be a manual copy step)
$repoRoot = Split-Path -Parent $PSScriptRoot
foreach ($f in @("index.html", "app.js", "app.css")) {
    $src = Join-Path $repoRoot "frontend/$f"
    $dst = Join-Path $repoRoot "android/assets/web/$f"
    if (Test-Path $src) { Copy-Item $src $dst -Force }
}


$ErrorActionPreference = "Stop"
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$root = Split-Path -Parent $here
$sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "$env:LOCALAPPDATA\Android\Sdk" }

$bt = Get-ChildItem "$sdk\build-tools" -Directory | Sort-Object Name -Descending | Select-Object -First 1
if (-not $bt) { throw "no build-tools under $sdk" }
$platform = Get-ChildItem "$sdk\platforms" -Directory | Where-Object { $_.Name -match "android-3[4-9]" } | Sort-Object Name -Descending | Select-Object -First 1
if (-not $platform) { throw "no android-34+ platform under $sdk" }
$androidJar = Join-Path $platform.FullName "android.jar"

$aapt2 = Join-Path $bt.FullName "aapt2.exe"
$d8 = Join-Path $bt.FullName "d8.bat"
$zipalign = Join-Path $bt.FullName "zipalign.exe"
$apksigner = Join-Path $bt.FullName "apksigner.bat"
foreach ($tool in @($aapt2, $d8, $zipalign, $apksigner, $androidJar)) {
    if (-not (Test-Path $tool)) { throw "missing: $tool" }
}

$build = Join-Path $here "build"
$classes = Join-Path $build "classes"
$dexOut = Join-Path $build "dex"
Remove-Item -Recurse -Force $classes, $dexOut, (Join-Path $build "res.zip"), (Join-Path $build "unsigned.apk"), (Join-Path $build "aligned.apk") -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $classes, $dexOut | Out-Null

if (-not $NoRust) {
    $ndk = Get-ChildItem "$sdk\ndk" -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $ndk) { throw "no NDK under $sdk" }
    $bin = Join-Path $ndk.FullName "toolchains\llvm\prebuilt\windows-x86_64\bin"
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = Join-Path $bin "aarch64-linux-android21-clang.cmd"
    $env:CC_aarch64_linux_android = $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER
    $env:AR_aarch64_linux_android = Join-Path $bin "llvm-ar.exe"
    Push-Location $root
    cargo build --release --target aarch64-linux-android -p mdrs --lib
    if ($AllAbis) {
        $env:CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER = Join-Path $bin "x86_64-linux-android21-clang.cmd"
        $env:CC_x86_64_linux_android = $env:CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER
        $env:AR_x86_64_linux_android = $env:AR_aarch64_linux_android
        cargo build --release --target x86_64-linux-android -p mdrs --lib
    }
    Pop-Location
}

Write-Host "== javac"
$javaSources = Get-ChildItem (Join-Path $here "src\rs\mdrs\app") -Filter *.java | ForEach-Object { $_.FullName }
& javac -source 8 -target 8 -encoding UTF-8 -Xlint:-options -nowarn -classpath $androidJar -d $classes @javaSources
if ($LASTEXITCODE -ne 0) { throw "javac failed" }

Write-Host "== d8"
$classFiles = Get-ChildItem $classes -Recurse -Filter *.class | ForEach-Object { $_.FullName }
& $d8 --release --lib $androidJar --min-api 24 --output $dexOut @classFiles
if ($LASTEXITCODE -ne 0) { throw "d8 failed" }

Write-Host "== aapt2"
& $aapt2 compile --dir (Join-Path $here "res") -o (Join-Path $build "res.zip")
if ($LASTEXITCODE -ne 0) { throw "aapt2 compile failed" }
$assetsDir = Join-Path $here "assets"
if (-not (Test-Path $assetsDir)) { throw "missing assets dir: $assetsDir" }
# aapt2's --version-code/--version-name do NOT override values that already
# exist in the manifest, so stamp them here and link the stamped copy.
$manifestText = [System.IO.File]::ReadAllText((Join-Path $here "AndroidManifest.xml"))
$manifestText = [regex]::Replace($manifestText, 'android:versionCode="\d+"', ('android:versionCode="' + $VersionCode + '"'))
$manifestText = [regex]::Replace($manifestText, 'android:versionName="[^"]*"', ('android:versionName="' + $VersionName + '"'))
$stamped = Join-Path $build "AndroidManifest.xml"
[System.IO.File]::WriteAllText($stamped, $manifestText, (New-Object System.Text.UTF8Encoding($false)))
& $aapt2 link -o (Join-Path $build "unsigned.apk") -I $androidJar --manifest $stamped --min-sdk-version 24 --target-sdk-version 34 (Join-Path $build "res.zip")
if ($LASTEXITCODE -ne 0) { throw "aapt2 link failed" }

Write-Host "== package dex + native lib"
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$apkPath = Join-Path $build "unsigned.apk"
$abis = @("arm64-v8a")
if ($AllAbis) { $abis += "x86_64" }
$zip = [System.IO.Compression.ZipFile]::Open($apkPath, "Update")
try {
    [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, (Join-Path $dexOut "classes.dex"), "classes.dex", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    # aapt2 -A writes Windows path separators, which AssetManager cannot open;
    # add the web bundle here with forward slashes.
    Get-ChildItem $assetsDir -Recurse -File | ForEach-Object {
        $rel = $_.FullName.Substring($assetsDir.Length + 1).Replace("\", "/")
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $_.FullName, "assets/$rel", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
    foreach ($abi in $abis) {
        $rustTarget = if ($abi -eq "x86_64") { "x86_64-linux-android" } else { "aarch64-linux-android" }
        $so = Join-Path $root "target\$rustTarget\release\libmdrs.so"
        if (-not (Test-Path $so)) { throw "missing native lib: $so (run with -Rust)" }
        [System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $so, "lib/$abi/libmdrs.so", [System.IO.Compression.CompressionLevel]::Optimal) | Out-Null
    }
} finally { $zip.Dispose() }

Write-Host "== zipalign + sign"
& $zipalign -f -p 4 $apkPath (Join-Path $build "aligned.apk")
if ($LASTEXITCODE -ne 0) { throw "zipalign failed" }

$ks = "$env:USERPROFILE\.android\debug.keystore"
if (-not (Test-Path $ks)) { throw "missing debug keystore: $ks" }
$dist = Join-Path $root "dist"
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$out = Join-Path $dist "mdrs.apk"
& $apksigner sign --ks $ks --ks-pass pass:android --key-pass pass:android --out $out (Join-Path $build "aligned.apk")
if ($LASTEXITCODE -ne 0) { throw "apksigner failed" }

& $apksigner verify --print-certs $out | Select-Object -First 2
$size = [math]::Round((Get-Item $out).Length / 1MB, 2)
Write-Host "OK -> $out ($size MB, $VersionName / $VersionCode, $($abis -join ', '))"