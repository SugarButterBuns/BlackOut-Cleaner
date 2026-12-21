# Builds BlackOut Cleaner into cleaner\out\:
#   BlackOutCleaner.apk               every CPU type in one APK; Android picks the right code
#   BlackOutCleaner-arm64-v8a.apk     64-bit ARM Android only (smaller)
#   BlackOutCleaner-armeabi-v7a.apk   32-bit ARM Android only (smaller); also runs on most
#                                     64-bit TVs, since they can usually run 32-bit apps too
#   BlackOutCleaner-x86_64.apk        with -Emulator: Intel/AMD, for the Android emulator
# All are signed with the same key and have the same version code, so any of them installs
# over any other.
#
# Needs: Rust with the Android targets, cargo-ndk (`cargo install cargo-ndk`), and an
# Android SDK with build-tools, a platform and the NDK (Android Studio installs all three).
#   .\build.ps1                 # arm64 + 32-bit arm: real TVs (many Google TVs run 32-bit Android)
#   .\build.ps1 -Emulator       # also x86_64, for testing in the Android emulator
#   .\build.ps1 -Abis x86_64    # only the ABIs listed (quicker while testing)
#
# It bundles BlackOut Launcher for the Launcher tab, built here with -NoPicture
# (..\launcher\out-plain\), so your own screensaver picture never ships inside the
# Cleaner: the Cleaner's launcher has a plain black screensaver.
param(
    [string]$Sdk = $(if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "$env:LOCALAPPDATA\Android\Sdk" }),
    [string]$Jdk = $(if ($env:JAVA_HOME) { $env:JAVA_HOME } else { "$env:ProgramFiles\Android\Android Studio\jbr" }),
    [switch]$Emulator,
    [string[]]$Abis = @('arm64-v8a', 'armeabi-v7a')
)
$ErrorActionPreference = 'Continue'   # tools print notes on stderr; $LASTEXITCODE catches failures
$here = $PSScriptRoot

$buildTools = (Get-ChildItem -Directory "$Sdk\build-tools" | Sort-Object { [version]($_.Name -replace '-.*') } | Select-Object -Last 1).FullName
$platform   = (Get-ChildItem -Directory "$Sdk\platforms" | Where-Object Name -match '^android-\d+$' |
               Sort-Object { [int]($_.Name -replace 'android-') } | Select-Object -Last 1).FullName
$ndk        = (Get-ChildItem -Directory "$Sdk\ndk" | Sort-Object { [version]$_.Name } | Select-Object -Last 1).FullName
foreach ($p in @("$buildTools\aapt2.exe", "$platform\android.jar", $ndk, "$Jdk\bin\keytool.exe")) {
    if (-not $p -or -not (Test-Path $p)) { throw "Missing $p - install the Android SDK, build-tools, a platform and the NDK" }
}
$env:ANDROID_HOME = $Sdk
$env:ANDROID_NDK_HOME = $ndk
$env:JAVA_HOME = $Jdk
$env:PATH = "$Jdk\bin;$env:PATH"

# The app's version comes from Cargo.toml: change `version` there for a new release.
# Android's versionCode is made from it (1.2.3 -> 10203), so each release counts higher
# and Android accepts it as an update.
$cargoToml = Get-Content -Raw (Join-Path $here 'Cargo.toml')
if ($cargoToml -notmatch '(?ms)^\[package\][^\[]*?^version\s*=\s*"(\d+)\.(\d+)\.(\d+)"') {
    throw 'Cargo.toml has no version = "MAJOR.MINOR.PATCH" in [package]'
}
$versionName = "$($Matches[1]).$($Matches[2]).$($Matches[3])"
if ([int]$Matches[2] -gt 99 -or [int]$Matches[3] -gt 99) { throw "Version ${versionName}: minor and patch must be 99 or less" }
$versionCode = [int]$Matches[1] * 10000 + [int]$Matches[2] * 100 + [int]$Matches[3]
Write-Host "Version $versionName (versionCode $versionCode)"

$out = Join-Path $here 'out'
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force "$out\lib", "$here\assets" | Out-Null

# 1. Rust -> lib/<abi>/libblackout_cleaner.so
if ($Emulator -and $Abis -notcontains 'x86_64') { $Abis += 'x86_64' }
$targets = $Abis | ForEach-Object { '-t', $_ }
Push-Location $here
& cargo ndk @targets -P 28 -o "$out\lib" build --release
$rc = $LASTEXITCODE
Pop-Location
if ($rc) { throw 'cargo ndk build failed' }

# 2. Bundle the launcher, always without a screensaver picture
$launcherDir = Join-Path (Split-Path $here) 'launcher'
$launcherApk = Join-Path $launcherDir 'out-plain\BlackOutLauncher.apk'
Remove-Item -Force "$here\assets\*" -ErrorAction SilentlyContinue
& (Join-Path $launcherDir 'build.ps1') -NoPicture | Select-Object -Last 1
if ($LASTEXITCODE -or -not (Test-Path $launcherApk)) {
    Write-Warning "The launcher didn't build - the Launcher tab won't be able to install it. Run ..\launcher\build.ps1 -NoPicture to see why."
} else {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $z = [System.IO.Compression.ZipFile]::OpenRead($launcherApk)
    $picture = @($z.Entries | Where-Object FullName -like 'res/raw/*')
    $z.Dispose()
    if ($picture) { throw "$launcherApk has a screensaver picture in it; it must not be bundled." }
    Copy-Item $launcherApk "$here\assets\BlackOutLauncher.apk"
}

# 3. Resources + manifest + assets
& "$buildTools\aapt2.exe" compile --dir "$here\res" -o "$out\res.zip"; if ($LASTEXITCODE) { throw 'aapt2 compile failed' }
& "$buildTools\aapt2.exe" link -I "$platform\android.jar" --manifest "$here\AndroidManifest.xml" -A "$here\assets" `
    -o "$out\unsigned.apk" --min-sdk-version 28 --target-sdk-version 34 --version-code $versionCode --version-name $versionName "$out\res.zip"
if ($LASTEXITCODE) { throw 'aapt2 link failed' }

# 4. Signing key. Your own key is made on the first build and reused after that, so
#    updates install over the old version. Keep cleaner\signing\ private and backed up.
$ks = Join-Path $here 'signing\cleaner.jks'
$pwFile = Join-Path $here 'signing\password.txt'
if (-not (Test-Path $ks)) {
    New-Item -ItemType Directory -Force (Split-Path $ks) | Out-Null
    $pw = -join ((48..57) + (65..90) + (97..122) | Get-Random -Count 24 | ForEach-Object { [char]$_ })
    [System.IO.File]::WriteAllText($pwFile, $pw)
    & keytool -genkeypair -keystore $ks -alias cleaner -keyalg RSA -keysize 2048 -validity 10000 `
        -storepass $pw -keypass $pw -dname 'CN=BlackOut Cleaner' 2>&1 | Out-Null
    if ($LASTEXITCODE) { throw 'keytool failed' }
}
$pw = Get-Content -Raw $pwFile

# 5. One APK per CPU type, plus one with all of them: add the native libraries, align, sign.
Add-Type -AssemblyName System.IO.Compression.FileSystem
function New-Apk([string]$Name, [string[]]$With) {
    $unsigned = "$out\$Name.unsigned.apk"
    $aligned = "$out\$Name.aligned.apk"
    Copy-Item "$out\unsigned.apk" $unsigned
    $z = [System.IO.Compression.ZipFile]::Open($unsigned, 'Update')
    foreach ($abi in $With) {
        foreach ($so in Get-ChildItem "$out\lib\$abi" -Filter *.so) {
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z, $so.FullName, "lib/$abi/$($so.Name)")
        }
    }
    $z.Dispose()
    & "$buildTools\zipalign.exe" -p -f 4 $unsigned $aligned; if ($LASTEXITCODE) { throw 'zipalign failed' }
    & "$buildTools\apksigner.bat" sign --ks $ks --ks-pass "pass:$pw" --out "$out\$Name.apk" $aligned
    if ($LASTEXITCODE) { throw 'apksigner failed' }
    & "$buildTools\apksigner.bat" verify "$out\$Name.apk"; if ($LASTEXITCODE) { throw 'verify failed' }
    Remove-Item $unsigned, $aligned, "$out\$Name.apk.idsig" -ErrorAction SilentlyContinue
    "Built: $out\$Name.apk ({0:N0} KB)" -f ((Get-Item "$out\$Name.apk").Length / 1KB)
}
New-Apk 'BlackOutCleaner' $Abis
if ($Abis.Count -gt 1) {
    foreach ($abi in $Abis) { New-Apk "BlackOutCleaner-$abi" @($abi) }
}
Remove-Item "$out\unsigned.apk" -ErrorAction SilentlyContinue
