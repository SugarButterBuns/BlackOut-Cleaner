# BlackOut Cleaner

A Google TV app, written in Rust, that cleans up the TV from the TV itself, using only the remote.

<p>
  <img src="../docs/cleaner-bloatware.png" width="49%" alt="The Bloatware tab on a fresh Google TV: three optional Google apps, each with a description, two ticked, and Remove selected (2)">
  <img src="../docs/cleaner-ad-blocking.png" width="49%" alt="The Ad blocking tab, with DNSForge on and a test showing 2 of 2 ad domains blocked">
</p>

<sub>Left: the Bloatware tab on a fresh Google TV, with two apps ticked to remove together. Right: ad blocking on, with the blocking test passed. Both taken in Google's Google TV emulator.</sub>

| Tab | What it does |
|---|---|
| **Overview** | Connects, scans the whole TV and sums it up: bloat found, the memory it uses, privacy concerns, ad blocking and launcher status. |
| **Bloatware** | Every package on the TV, sorted into **Recommended**, **Optional**, **Suspected** and **All apps**. Each has a description. Remove or disable one at a time, or tick several and remove or disable them all in one go. |
| **Privacy** | Tracking apps (ACR), Wi-Fi and Bluetooth background scanning, location, accessibility services that can read the screen, apps holding the microphone, camera or location, the advertising ID, Privacy Sandbox, usage & diagnostics, and Network debugging itself. Fixes what it can, and opens the right settings screen for what only Google's settings can change. |
| **Ad blocking** | Blocks ad and tracking domains for every app through encrypted Private DNS (AdGuard, DNSForge, Control D and more). Checks the internet still works afterwards, and puts the old setting back if it doesn't. |
| **Launcher** | One-click install of [BlackOut Launcher](../README.md#blackout-launcher): installs it, makes it the Home app and turns on its Home-button service. One click to go back to Google TV's home screen. |
| **Restore** | Everything that came with the TV and was removed or disabled, with Restore for each, or all at once. |

Nothing changes without a confirmation dialog, and each dialog starts on **Cancel**.

## How it gets permission

Android doesn't let ordinary apps uninstall other apps or change secure settings. ADB can. So BlackOut Cleaner has its own small ADB client (`src/adb.rs`) and connects to the TV's **own** ADB at `127.0.0.1:5555`, the port **Network debugging** opens. The TV asks *"Allow USB debugging?"* once; tick **Always allow**. After that the app runs commands as Android's `shell` user, exactly as a PC running `adb shell` would. No PC, no root, no Shizuku.

When you've finished, use **Privacy → Network debugging → Turn off now**. While it's on, any device on your network can ask to control the TV.

## What "remove" means

- **Apps that came with the TV** are uninstalled for the TV's user (`pm uninstall --user 0`). Their factory copy stays on the read-only system partition, because deleting it needs root. That's what makes **Restore** possible (`cmd package install-existing`), and a factory reset brings everything back.
- **Apps you installed** are uninstalled completely.
- **Disable** (`pm disable-user`) is the gentlest option: the app stays installed but can't run.
- **Protected** packages are never offered for removal. A package is protected when:
  - the catalog lists it as essential (Google TV's launcher, setupwraith, Play Store, Play services, Cast, the remote service, chipset and factory services and the rest of the rules from [DEBLOAT.md](../DEBLOAT.md));
  - the TV reports it as a core part: Android keeps it running (`PERSISTENT`), it's in a locked system module (`/apex/`), it's a resource overlay with no code, it runs as a core system user (ID below 10000) or shares a system user ID;
  - it's in use right now as the keyboard, the screensaver, an accessibility service or a default app;
  - its name starts with an Android, Google, chipset-maker (Realtek, MediaTek, Amlogic and others) or TV-maker (Sony, TCL, Philips, Hisense, Xiaomi and others) prefix, or contains words such as `update`, `factory` or `framework`.

  The catalog wins over these rules, which is how known bloat such as Realtek's karaoke app can still be removed. Apps you installed yourself are only protected while in use.
- **Every package has a description.** The catalog in `src/catalog.rs` describes each package found on a Realtek Google TV (146 entries); anything else gets the reason it's protected, or says it's unknown.

## Ad blocking: what it can't do

Private DNS blocks whole domains. It can't block ads served from the same domain as the content (YouTube's video ads), or apps that use their own DNS. It does block ad and tracking servers for every other app, the Google TV home screen included, with nothing running in the background.

## Download

Ready-made, signed APKs are on the **[Releases page](https://github.com/SugarButterBuns/BlackOut-Cleaner/releases/latest)**, so you don't need to build anything:

| File | For |
|---|---|
| `BlackOutCleaner-<version>-armeabi-v7a.apk` | Most Google TVs: many run 32-bit Android even on a 64-bit chip |
| `BlackOutCleaner-<version>-arm64-v8a.apk` | TVs running 64-bit Android |
| `BlackOutCleaner-<version>-universal.apk` | Either, when you don't know which (about twice the size) |

`adb shell getprop ro.product.cpu.abilist` tells you which: if it starts with `arm64-v8a`, use the arm64 file. Every release APK is signed with the same key, so each update installs over the last. `SHA256SUMS.txt` in each release has the checksums.

## Build

To build it yourself instead, from a terminal in the repository's top folder (one up from this one), on Windows, macOS or Linux:

```sh
cargo install cargo-ndk           # once
cargo xtask cleaner               # arm64 + 32-bit arm (many Google TVs run 32-bit Android)
cargo xtask cleaner --emulator    # also x86_64, for the Android emulator
```

`--abis arm64-v8a` builds only the CPU types listed; `--sdk` and `--jdk` point at an Android SDK and JDK when they aren't found on their own (`ANDROID_HOME`, `JAVA_HOME`, or where Android Studio puts them). The build steps are in [`../xtask/src/cleaner.rs`](../xtask/src/cleaner.rs).

The build also builds BlackOut Launcher for the Launcher tab, with `--no-picture`: the
launcher inside the Cleaner always has a plain black screensaver, never your own picture
from `launcher/res/raw/`. The build stops if a picture somehow ends up in it, and if the
launcher doesn't build, since the Launcher tab would then have nothing to install.

The build makes one APK per CPU type plus one with all of them, in `out/`:

| APK | For | Size |
|---|---|---|
| `BlackOutCleaner-armeabi-v7a.apk` | TVs running 32-bit Android: most budget Google TVs, even ones with a 64-bit chip (Android reports `armeabi-v7a` only) | ~2.1 MB |
| `BlackOutCleaner-arm64-v8a.apk` | TVs running 64-bit Android (Android reports `arm64-v8a`) | ~2.1 MB |
| `BlackOutCleaner.apk` | Any ARM TV, when you don't know which. Android installs only the code that fits. | ~4.2 MB |
| `BlackOutCleaner-x86_64.apk` | The Android emulator (with `--emulator`) | ~2.4 MB |

To see which one a TV needs: `adb shell getprop ro.product.cpu.abilist`. A wrong one is refused at install (`INSTALL_FAILED_NO_MATCHING_ABIS`) and changes nothing. All share one signing key and version, so any of them installs over any other.

**Version:** the build takes it from `version` in `Cargo.toml`, and Android's version code is worked out from it (`0.2.0` becomes `200`, `1.2.3` becomes `10203`). For a new release, raise `version` there; nothing else needs changing. Each part after the first must be 99 or less.

It needs Rust with the Android targets (`rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`) and the Android SDK, build-tools and NDK from Android Studio. The first build creates your own signing key in `signing/` (git-ignored).

`Cargo.lock` pins `jobserver` to 0.1.32: newer versions pull `getrandom` 0.4 into the Windows-side build, and on the `windows-gnu` toolchain that needs a full MinGW `dlltool`. For the same reason the build tool in `xtask/` uses only pure-Rust crates, with its own small zip code instead of the `zip` crate.

## Install

Turn on **Network debugging** on the TV (**Settings → System → Developer options**), then from a PC on the same network:

```sh
adb connect TV_IP:5555
adb -s TV_IP:5555 install -r BlackOutCleaner-0.1.0-armeabi-v7a.apk   # a downloaded release
adb -s TV_IP:5555 install -r out/BlackOutCleaner.apk                  # or your own build
```

Then open **BlackOut Cleaner** from the TV's apps. The first time, tick **Always allow** on the "Allow USB debugging?" prompt.

An APK you built yourself is signed with your own key, not the release key, so Android won't install one over the other: uninstall the app first to switch.

## Tests

The parsers, the catalog rules and the ADB key code have unit tests. They run on Android, so run them in the emulator:

```sh
cargo ndk -t x86_64 -P 28 test --no-run
adb push <test binary> /data/local/tmp/cleaner-tests
adb shell /data/local/tmp/cleaner-tests
```

The build tool's own tests (its zip code, version numbers and passwords) run on your PC: `cargo test --manifest-path xtask/Cargo.toml` from the top folder.

## Code map

| File | What's in it |
|---|---|
| `src/adb.rs` | ADB wire protocol: connect, RSA login, shell commands, streaming APK install |
| `src/adbkey.rs` | The app's RSA key and Android's `RSAPublicKey` format |
| `src/catalog.rs` | Known bloat, protected packages, tracking-name patterns |
| `src/scan.rs` | Reads packages, memory, settings, permissions; builds the privacy checks |
| `src/dns.rs` | Private DNS providers, switching and testing |
| `src/launcher.rs` | BlackOut Launcher install, screensaver and removal |
| `src/worker.rs` | Background thread that owns the connection |
| `src/ui.rs` | The TV interface and D-pad focus handling (egui) |
| `src/lib.rs` | `android_main`, the NativeActivity entry point |
