//! `cargo xtask cleaner`: builds BlackOut Cleaner (Rust) into cleaner/out/:
//!
//!   BlackOutCleaner.apk               every CPU type in one APK; Android picks the right code
//!   BlackOutCleaner-arm64-v8a.apk     64-bit ARM
//!   BlackOutCleaner-armeabi-v7a.apk   32-bit ARM: most Google TVs run 32-bit Android, even
//!                                     64-bit TVs, since they can usually run 32-bit apps too
//!   BlackOutCleaner-x86_64.apk        with --emulator: Intel/AMD, for the Android emulator
//!
//! All are signed with the same key and have the same version code, so any of them
//! installs over any other.
//!
//! It bundles BlackOut Launcher for the Launcher tab, built with --no-picture
//! (launcher/out-plain/), so your own screensaver picture never ships inside the Cleaner.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::sign::{Key, align_and_sign};
use crate::tools::{self, Env, bin, run};
use crate::{launcher, zip};

pub struct Options {
    pub sdk: Option<PathBuf>,
    pub jdk: Option<PathBuf>,
    pub emulator: bool,
    pub abis: Vec<String>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            sdk: None,
            jdk: None,
            emulator: false,
            abis: vec!["arm64-v8a".into(), "armeabi-v7a".into()],
        }
    }
}

pub fn build(mut opts: Options) -> Result<()> {
    let here = tools::repo_root().join("cleaner");
    let sdk = tools::android_sdk(opts.sdk)?;
    let build_tools = tools::newest_version_dir(&sdk.join("build-tools"))?;
    let platform = newest_platform(&sdk.join("platforms"))?;
    let ndk = tools::newest_version_dir(&sdk.join("ndk"))
        .context("no Android NDK: install it from Android Studio's SDK Manager")?;
    let mut env = Env::new(tools::jdk(opts.jdk)?)?;
    env.set("ANDROID_HOME", &sdk);
    env.set("ANDROID_NDK_HOME", &ndk);

    let (version_name, version_code) = version(&fs::read_to_string(here.join("Cargo.toml"))?)?;
    println!("Version {version_name} (versionCode {version_code})");

    let out = here.join("out");
    tools::fresh_dir(&out)?;
    let assets = here.join("assets");
    tools::fresh_dir(&assets)?;

    // 1. Rust -> lib/<abi>/libblackout_cleaner.so
    if opts.emulator && !opts.abis.iter().any(|a| a == "x86_64") {
        opts.abis.push("x86_64".into());
    }
    // cargo-ndk is run through the same `cargo` that's running this tool.
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut cmd = env.command(cargo);
    cmd.current_dir(&here).arg("ndk");
    for abi in &opts.abis {
        cmd.args(["-t", abi]);
    }
    run(
        cmd.args(["-P", "28", "-o"])
            .arg(out.join("lib"))
            .args(["build", "--release"]),
        "cargo ndk build",
    )?;

    // 2. Bundle the launcher, always without a screensaver picture.
    match launcher::build(launcher::Options {
        no_picture: true,
        ..Default::default()
    }) {
        Ok(apk) => {
            let archive = zip::Archive::open(&apk)?;
            if archive
                .entries
                .iter()
                .any(|e| e.name.starts_with("res/raw/"))
            {
                bail!(
                    "{} has a screensaver picture in it; it must not be bundled",
                    apk.display()
                );
            }
            fs::copy(&apk, assets.join("BlackOutLauncher.apk"))?;
        }
        Err(e) => eprintln!(
            "warning: the launcher didn't build, so the Launcher tab won't be able to install it: {e:#}\n\
             Run `cargo xtask launcher --no-picture` to see why."
        ),
    }

    // 3. Resources, manifest and assets.
    let aapt2 = bin(&build_tools, "aapt2")?;
    let res_zip = out.join("res.zip");
    run(
        env.command(&aapt2)
            .args(["compile", "--dir"])
            .arg(here.join("res"))
            .arg("-o")
            .arg(&res_zip),
        "aapt2 compile",
    )?;
    let unsigned = out.join("unsigned.apk");
    run(
        env.command(&aapt2)
            .args(["link", "-I"])
            .arg(platform.join("android.jar"))
            .arg("--manifest")
            .arg(here.join("AndroidManifest.xml"))
            .arg("-A")
            .arg(&assets)
            .arg("-o")
            .arg(&unsigned)
            .args(["--min-sdk-version", "28", "--target-sdk-version", "34"])
            .arg("--version-code")
            .arg(version_code.to_string())
            .arg("--version-name")
            .arg(&version_name)
            .arg(&res_zip),
        "aapt2 link",
    )?;

    // 4. Signing key.
    let key = Key::load_or_create(
        &env,
        &here.join("signing"),
        "cleaner.jks",
        "cleaner",
        "BlackOut Cleaner",
    )?;

    // 5. One APK per CPU type, plus one with all of them.
    let make_apk = |name: &str, abis: &[String]| -> Result<()> {
        let apk_unsigned = out.join(format!("{name}.unsigned.apk"));
        fs::copy(&unsigned, &apk_unsigned)?;
        let mut libs = Vec::new();
        for abi in abis {
            for so in tools::files_with_ext(&out.join("lib").join(abi), "so")? {
                let file = so
                    .file_name()
                    .context("library has no name")?
                    .to_string_lossy()
                    .into_owned();
                libs.push((format!("lib/{abi}/{file}"), so));
            }
        }
        ensure!(!libs.is_empty(), "no native library was built for {abis:?}");
        let entries: Vec<(String, &Path)> = libs
            .iter()
            .map(|(name, path)| (name.clone(), path.as_path()))
            .collect();
        zip::append(&apk_unsigned, &entries)?;
        let apk = out.join(format!("{name}.apk"));
        align_and_sign(&env, &build_tools, &key, &apk_unsigned, &apk)?;
        fs::remove_file(&apk_unsigned)?;
        tools::report_built(&apk)
    };
    make_apk("BlackOutCleaner", &opts.abis)?;
    if opts.abis.len() > 1 {
        for abi in &opts.abis {
            make_apk(&format!("BlackOutCleaner-{abi}"), std::slice::from_ref(abi))?;
        }
    }
    fs::remove_file(&unsigned)?;
    Ok(())
}

/// The newest `platforms/android-<number>`: compared as numbers, ignoring previews
/// such as `android-VanillaIceCream`.
fn newest_platform(platforms: &Path) -> Result<PathBuf> {
    fs::read_dir(platforms)
        .with_context(|| format!("can't read {}", platforms.display()))?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let api: u32 = e
                .file_name()
                .to_str()?
                .strip_prefix("android-")?
                .parse()
                .ok()?;
            Some((api, e.path()))
        })
        .filter(|(_, path)| path.join("android.jar").is_file())
        .max_by_key(|(api, _)| *api)
        .map(|(_, path)| path)
        .context("no Android platform installed: add one in Android Studio's SDK Manager")
}

/// The app's version, from `version` in Cargo.toml's [package] section, and Android's
/// version code made from it: MAJOR * 10000 + MINOR * 100 + PATCH, so 1.2.3 is 10203
/// and every later version gets a higher number, which Android needs to accept an update.
fn version(cargo_toml: &str) -> Result<(String, u32)> {
    let mut in_package = false;
    for line in cargo_toml.lines().map(str::trim) {
        if line.starts_with('[') {
            in_package = line == "[package]";
        } else if in_package
            && let Some(value) = line.strip_prefix("version")
            && let Some(value) = value.trim_start().strip_prefix('=')
        {
            let name = value.trim().trim_matches('"');
            let parts: Vec<u32> = name
                .split('.')
                .map(|p| {
                    p.parse()
                        .with_context(|| format!("version {name:?} isn't MAJOR.MINOR.PATCH"))
                })
                .collect::<Result<_>>()?;
            let [major, minor, patch] = parts[..] else {
                bail!("version {name:?} isn't MAJOR.MINOR.PATCH");
            };
            ensure!(
                minor <= 99 && patch <= 99,
                "version {name}: minor and patch must be 99 or less"
            );
            return Ok((name.to_string(), major * 10000 + minor * 100 + patch));
        }
    }
    bail!("Cargo.toml has no version in [package]")
}

#[cfg(test)]
mod tests {
    use super::version;

    #[test]
    fn version_codes() {
        let toml = |v: &str| {
            format!(
                "[package]\nname = \"x\"\nversion = \"{v}\"\nrust-version = \"1.95\"\n\n[lib]\n"
            )
        };
        assert_eq!(version(&toml("0.1.0")).unwrap(), ("0.1.0".into(), 100));
        assert_eq!(version(&toml("0.2.0")).unwrap(), ("0.2.0".into(), 200));
        assert_eq!(version(&toml("1.2.3")).unwrap(), ("1.2.3".into(), 10203));
        assert!(version(&toml("0.1.100")).is_err());
        assert!(version(&toml("1.2")).is_err());
        // `rust-version` and versions in other sections don't count.
        assert!(
            version("[package]\nrust-version = \"1.95\"\n[dependencies]\nversion = \"1.0.0\"\n")
                .is_err()
        );
    }
}
