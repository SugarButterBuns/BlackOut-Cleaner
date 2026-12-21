# BlackOut Cleaner

Debloat, privacy and ad blocking for Google TV, done from the TV itself with the remote. Plus **BlackOut Launcher**, a tiny pure-black home screen made for OLED TVs, and a guide to safely debloating your TV by hand with [Claude Code](https://claude.com/claude-code).

| Part | What it is |
|---|---|
| **[BlackOut Cleaner](cleaner/README.md)** (`cleaner/`) | A TV app written in Rust. It scans every package on the TV, describes what each one does and removes or disables bloat in one go (protecting what the TV needs), fixes privacy settings, blocks ads and trackers for the whole TV through encrypted Private DNS, and installs BlackOut Launcher in one click. Everything can be undone from its Restore tab. |
| **[BlackOut Launcher](#blackout-launcher)** (`launcher/`) | A 16 KB home screen: pure black, the date and time, and one row of your apps. No ads or recommendations. |
| **[Debloat guide](DEBLOAT.md)** | The step-by-step guide to debloating with ADB from a PC: the exact package list and how to undo everything. |

## BlackOut Cleaner

<p>
  <img src="docs/cleaner-bloatware.png" width="49%" alt="The Bloatware tab on a fresh Google TV: three optional Google apps, each with a description, two ticked, and Remove selected (2)">
  <img src="docs/cleaner-ad-blocking.png" width="49%" alt="The Ad blocking tab, with DNSForge on and a test showing 2 of 2 ad domains blocked">
</p>

<sub>Left: the Bloatware tab on a fresh Google TV, with two apps ticked to remove together. Right: ad blocking on, with the blocking test passed. Both taken in Google's Google TV emulator.</sub>

- **Bloatware:** every package, sorted into Recommended, Optional and Suspected, each with a description. Tick several and remove or disable them all at once. Anything the TV needs to work is protected and never offered.
- **Privacy:** tracking apps, background Wi-Fi and Bluetooth scanning, location, apps holding the microphone, camera or location, the advertising ID and Google's usage reporting.
- **Ad blocking:** AdGuard, DNSForge, Control D and more, set as the TV's Private DNS. It checks the internet still works and puts the old setting back if it doesn't.
- **No PC or root needed after setup:** it uses the TV's own Network debugging.

### Download and install

No build needed: the ready-made APKs are on the **[Releases page](https://github.com/SugarButterBuns/BlackOut-Cleaner/releases/latest)**.

1. **Pick the file for your TV.** `BlackOutCleaner-…-armeabi-v7a.apk` suits most Google TVs, since many run 32-bit Android even on a 64-bit chip. Use `…-arm64-v8a.apk` if `adb shell getprop ro.product.cpu.abilist` starts with `arm64-v8a`, or `…-universal.apk` if you're not sure.
2. **On the TV:** **Settings → System → About**, press OK on **Android TV OS build** 7 times. Then go to **Settings → System → Developer options** and turn on **Network debugging**.
3. **Install it** from a PC on the same network, with ADB ([Google's Platform-Tools](https://developer.android.com/tools/releases/platform-tools)), replacing `TV_IP` with your TV's IP address:
   ```bash
   adb connect TV_IP:5555
   adb -s TV_IP:5555 install -r BlackOutCleaner-0.1.0-armeabi-v7a.apk
   ```
   Any other way of sideloading an APK works too.
4. **Open BlackOut Cleaner** on the TV. The first time, the TV asks **"Allow USB debugging?"**: tick **Always allow**, then **Allow**. From then on it needs no PC.
5. **When you've finished,** turn Network debugging off: **Privacy → Network debugging → Turn off now**.

Each release lists SHA-256 checksums in `SHA256SUMS.txt`. To build it yourself instead, see **[cleaner/README.md](cleaner/README.md)**.

## BlackOut Launcher

![BlackOut Launcher on a Sansui 4K Google TV](docs/home-screen.png)

- **Pure black `#000000` background**: OLED pixels stay off.
- **Date and time** centered at the top. They're display-only and can't be selected.
- **Your apps in one row**: no ads, recommendations or rows of content.
- **No animations, highlights or glow**: the focused app's icon just gets 5% bigger, instantly.
- **Optional picture screensaver**: one image, fitted whole on black. With no image, it's plain black.
- **16 KB app**, about 55 MB of memory, compared with 130–150 MB for the launcher it replaced.

The app's internal package ID is `dev.blackhome.launcher` (from its first name, Black Home); you'll see it in the ADB commands below. BlackOut Cleaner can install it for you in one click, or follow the steps below.

---

## Which TVs does this work on?

Everything here needs **Android**, with ADB debugging available in Developer options.

| TV / device | Cleaner | Launcher | Debloat guide |
|---|---|---|---|
| **Google TV** (Android 9+), e.g. Sony Bravia, TCL, Hisense, Sansui and Philips Google TV models, Chromecast with Google TV, Google TV Streamer | ✅ **Works.** Tested on a Sansui 4K Google TV (Android 14). Its list of known packages is widest for Realtek-based TVs; elsewhere more apps show as unknown. | ✅ **Works.** Tested on a Sansui 4K Google TV (Android 14). Other models should work but are untested. | ✅ Works. Package names differ by brand, so check your own list first. |
| **Android TV** with the older home screen (not the Google TV interface), e.g. Nvidia Shield, older Sony/Philips/Sharp sets, Xiaomi Mi Box | ⚠️ **Should work** on Android 9+, but untested. | ⚠️ **Not yet.** It installs, but the Home button still goes to the old home screen, because the redirect only watches Google TV's launcher. | ✅ Works. Same rules; package names differ. |
| **Amazon Fire TV** (Fire OS) | ⚠️ Untested. Amazon's apps aren't in its list, so most would show as unknown. | ❌ No. Fire OS blocks replacing its home screen. | ⚠️ Partly. ADB works, but the packages are Amazon's and aren't covered by this guide. |
| **LG** (webOS) | ❌ No | ❌ No | ❌ No |
| **Samsung** (Tizen) | ❌ No | ❌ No | ❌ No |
| **Roku TV** | ❌ No | ❌ No | ❌ No |
| **Hisense / Toshiba VIDAA**, **Vizio SmartCast**, **Panasonic** (My Home Screen) | ❌ No | ❌ No | ❌ No |
| **Apple TV** (tvOS) | ❌ No | ❌ No | ❌ No |

**Don't know which you have?** If your TV has the **Google Play Store**, it's Google TV or Android TV. On Google TV, the home screen has tabs along the top ("For you", "Movies", "Shows" and so on), and Settings says "Google TV".

---

## How the launcher's Home button works (and its one limitation)

Google TV always sends the remote's Home button to its own launcher. On the tested TV it ignores the "default home app" setting, and the Home key never reaches other apps. So BlackOut Launcher includes a small **accessibility service** that watches for Google TV's home screen and immediately replaces it with BlackOut Launcher. This is the same approach other custom launchers like Monet use.

- When you press Home, Google TV's home screen flashes for about **125–185 ms** before BlackOut Launcher takes over.
- Google TV's launcher stays installed, so the remote's **Settings button still works**: it opens Google TV's settings panel.
- The only way to remove the flash is to disable Google TV's launcher, which can crash-loop some TVs or wipe the saved Wi-Fi (see the credits below). BlackOut Launcher deliberately doesn't do that.

## Install the launcher

You need a Windows PC on the same network as the TV, and ADB ([Google's Platform-Tools](https://developer.android.com/tools/releases/platform-tools)).

1. **On the TV:** **Settings → System → About**, press OK on **Android TV OS build** 7 times. Then go to **Settings → System → Developer options** and turn on **Network debugging** (or USB debugging).
2. **Get the APK:** download `BlackOutLauncher-….apk` from the **[Releases page](https://github.com/SugarButterBuns/BlackOut-Cleaner/releases/latest)**, or build it yourself (see the next section). Its screensaver is plain black; build it yourself to use your own picture. (BlackOut Cleaner can do steps 3 and 4 for you instead.)
3. **Install and set it up**, replacing `TV_IP` with your TV's IP address:
   ```bash
   adb connect TV_IP:5555
   adb -s TV_IP:5555 install -r BlackOutLauncher-1.0.apk   # or launcher/out/BlackOutLauncher.apk if you built it
   adb -s TV_IP:5555 shell cmd package set-home-activity dev.blackhome.launcher/.HomeActivity
   adb -s TV_IP:5555 shell settings put secure enabled_accessibility_services dev.blackhome.launcher/.HomeKeyService
   adb -s TV_IP:5555 shell settings put secure accessibility_enabled 1
   ```
   On the TV, accept the **"Allow USB debugging?"** prompt, and tick **Always allow** first.

   Only one app can catch the Home button at a time. The `enabled_accessibility_services` line replaces any other launcher's service, such as Monet's.
4. **Optional:** use BlackOut Launcher's screensaver:
   ```bash
   adb -s TV_IP:5555 shell settings put secure screensaver_components dev.blackhome.launcher/.PictureScreensaver
   ```

## Build the launcher

You need [Rust](https://rustup.rs). Then, from a terminal in this folder, on Windows, macOS or Linux:

```sh
# One-time: downloads JDK 17 + Android build-tools 34 + platform 34 into ./toolchain (~300 MB).
# Read the Android SDK License first: https://developer.android.com/studio/terms
cargo xtask toolchain --accept-android-sdk-license

cargo xtask launcher
```

If you already have Android Studio, skip the download: the build then uses `JAVA_HOME` (or Android Studio's own Java) and the Android SDK, which needs build-tools and Android 14 (API 34). Or point at them with `--jdk`, `--build-tools` and `--android-jar`.

The build steps are a small Rust program in [`xtask/`](xtask/src/main.rs), run through `cargo xtask` (an alias in `.cargo/config.toml`). Run it from this folder; `cargo xtask` on its own lists every task and option.

The first build creates **your own signing key** in `launcher/signing/`. It's git-ignored, so keep it private and backed up. Updates must be signed with the same key, or you'll have to uninstall BlackOut Launcher first.

## Customize the launcher

| What | Where |
|---|---|
| Which apps appear, and their order | The `APPS` list at the top of [`HomeActivity.java`](launcher/src/dev/blackhome/launcher/HomeActivity.java). Use package names, e.g. `com.netflix.ninja`. Also add each one to `<queries>` in [`AndroidManifest.xml`](launcher/AndroidManifest.xml), or Android 11+ hides it from the app. |
| Screensaver picture | Put your image at `launcher/res/raw/screensaver.webp` (or `.jpg` / `.png`) before building. Leave it out for a plain black screensaver. The folder is git-ignored, and `cargo xtask launcher --no-picture` builds without it (into `launcher/out-plain/`). BlackOut Cleaner always bundles that plain build, so your picture is never shared with it. |
| Focus size | `FOCUS_SCALE` in `HomeActivity.java` (default `1.05f`) |
| Clock format and colour | `setFormat12Hour` / `setFormat24Hour` / `setTextColor` in `HomeActivity.java` |

Apps you install later **don't appear automatically**; add them to the list and rebuild.

**OLED tip:** a still, bright screensaver can burn in over hours. Set the TV to turn off after a while on the screensaver. For example, 70 minutes after the last button press, which is 10 minutes to the screensaver plus 1 hour on it:
```bash
adb -s TV_IP:5555 shell settings put secure sleep_timeout 4200000
```

## Uninstall the launcher

```bash
adb -s TV_IP:5555 shell settings put secure enabled_accessibility_services '""'
adb -s TV_IP:5555 uninstall dev.blackhome.launcher
```
Google TV's own home screen comes back straight away.

## Credits

Two projects pointed the way. Thanks to their authors:

- **[mihirgupta0900/tv-home](https://github.com/mihirgupta0900/tv-home)**: a minimal Apple TV-style launcher for Google TV that also debloats the TV over Wi-Fi, driven by Claude Code. It showed this was possible and documented the `pm disable-user` approach, the restore-list pattern and the `setupwraith` Home-button gotcha.
- **[Gathin23/cleanyourtv](https://github.com/Gathin23/cleanyourtv/)**: a TV debloat and launcher toolkit. Its warnings shaped what this guide leaves alone: don't disable the stock launcher or `setupwraith` (it can wipe the saved Wi-Fi network and crash-loop Home), and use only `disable-user`, never uninstall.

No code was copied from either project; BlackOut Cleaner and BlackOut Launcher were written from scratch. Built and tested with [Claude Code](https://claude.com/claude-code). Build tools: [Rust](https://www.rust-lang.org/) with [egui](https://github.com/emilk/egui) and [cargo-ndk](https://github.com/bbqsrc/cargo-ndk) for the Cleaner, [Eclipse Temurin](https://adoptium.net/) JDK and the Android SDK for the launcher.

## Disclaimer

This changes system settings on your TV. Everything here is reversible, but you use it at your own risk. BlackOut Cleaner and BlackOut Launcher aren't affiliated with Google, Sansui or any TV maker.

## License

[MIT](LICENSE)
