//! `cargo xtask launcher`: builds BlackOut Launcher (Java) into launcher/out/.
//!
//! With `--no-picture` it leaves out your screensaver picture (launcher/res/raw/) and
//! builds into launcher/out-plain/ instead, so your own build in launcher/out/ is kept.
//! BlackOut Cleaner bundles that plain build, so a shared Cleaner never carries your
//! picture.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::sign::{Key, align_and_sign};
use crate::tools::{self, Env, bin, run};
use crate::zip;

#[derive(Default)]
pub struct Options {
    pub no_picture: bool,
    pub jdk: Option<PathBuf>,
    /// The Android SDK to take build-tools and android.jar from, if not given directly.
    pub sdk: Option<PathBuf>,
    pub build_tools: Option<PathBuf>,
    pub android_jar: Option<PathBuf>,
}

/// Builds the launcher and returns the APK's path.
pub fn build(opts: Options) -> Result<PathBuf> {
    let root = tools::repo_root();
    let here = root.join("launcher");
    let (jdk, build_tools, android_jar) = find_tools(&root, &opts)?;
    let env = Env::new(jdk)?;

    let out = here.join(if opts.no_picture { "out-plain" } else { "out" });
    tools::fresh_dir(&out)?;
    for dir in ["classes", "gen", "dex"] {
        fs::create_dir_all(out.join(dir))?;
    }

    // 1. Resources and manifest.
    let res = if opts.no_picture {
        // A copy of res/ without raw/, where the picture lives.
        let copy = out.join("res");
        tools::copy_dir(&here.join("res"), &copy, &["raw"])?;
        copy
    } else {
        here.join("res")
    };
    let aapt2 = bin(&build_tools, "aapt2")?;
    let res_zip = out.join("res.zip");
    run(
        env.command(&aapt2)
            .args(["compile", "--dir"])
            .arg(&res)
            .arg("-o")
            .arg(&res_zip),
        "aapt2 compile",
    )?;
    let unsigned = out.join("unsigned.apk");
    run(
        env.command(&aapt2)
            .args(["link", "-I"])
            .arg(&android_jar)
            .arg("--manifest")
            .arg(here.join("AndroidManifest.xml"))
            .arg("-o")
            .arg(&unsigned)
            .arg("--java")
            .arg(out.join("gen"))
            .args(["--min-sdk-version", "28", "--target-sdk-version", "34"])
            .args(["--version-code", "2", "--version-name", "1.1"])
            .arg(&res_zip),
        "aapt2 link",
    )?;

    // 2. Java -> classes -> dex.
    let mut sources = tools::files_with_ext(&here.join("src"), "java")?;
    sources.extend(tools::files_with_ext(&out.join("gen"), "java")?);
    run(
        env.command(env.java_tool("javac")?)
            .args(["--release", "8", "-classpath"])
            .arg(&android_jar)
            .args(["-nowarn", "-d"])
            .arg(out.join("classes"))
            .args(&sources),
        "javac",
    )?;
    let classes = tools::files_with_ext(&out.join("classes"), "class")?;
    run(
        env.command(bin(&build_tools, "d8")?)
            .args(["--release", "--min-api", "28", "--lib"])
            .arg(&android_jar)
            .arg("--output")
            .arg(out.join("dex"))
            .args(&classes),
        "d8",
    )?;

    // 3. Add classes.dex to the APK.
    let dex = out.join("dex").join("classes.dex");
    zip::append(&unsigned, &[("classes.dex".to_string(), dex.as_path())])?;

    // 4. Align and sign.
    let key = Key::load_or_create(
        &env,
        &here.join("signing"),
        "blackhome.jks",
        "blackhome",
        "BlackOut Launcher",
    )?;
    let apk = out.join("BlackOutLauncher.apk");
    align_and_sign(&env, &build_tools, &key, &unsigned, &apk)?;
    tools::report_built(&apk)?;
    Ok(apk)
}

/// JDK 17, build-tools and the API 34 android.jar: the ones given, else what
/// `cargo xtask toolchain` downloaded into toolchain/, else JAVA_HOME and the Android SDK.
fn find_tools(root: &Path, opts: &Options) -> Result<(PathBuf, PathBuf, PathBuf)> {
    let toolchain = root.join("toolchain");
    // Subfolders of toolchain/, in name order.
    let downloaded: Vec<PathBuf> = match fs::read_dir(&toolchain) {
        Ok(entries) => {
            let mut dirs: Vec<_> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            dirs
        }
        Err(_) => Vec::new(),
    };
    // A downloaded JDK: jdk-*/ on Windows and Linux, jdk-*/Contents/Home on macOS. The
    // newest wins if an older download is still there.
    let downloaded_jdk = downloaded
        .iter()
        .filter(|d| {
            d.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("jdk"))
        })
        .max_by_key(|d| tools::version_key(&d.file_name().unwrap_or_default().to_string_lossy()))
        .into_iter()
        .flat_map(|d| [d.clone(), d.join("Contents").join("Home")])
        .find(|d| bin(&d.join("bin"), "javac").is_ok());
    let downloaded_build_tools = downloaded.iter().find(|d| bin(d, "aapt2").is_ok()).cloned();
    let downloaded_jar = downloaded
        .iter()
        .map(|d| d.join("android.jar"))
        .find(|j| j.is_file());

    let jdk = match opts.jdk.clone() {
        Some(jdk) => tools::jdk(Some(jdk))?,
        None => match downloaded_jdk {
            Some(jdk) => jdk,
            None => tools::jdk(None)?,
        },
    };
    let sdk = || tools::android_sdk(opts.sdk.clone());
    let build_tools = match opts.build_tools.clone().or(downloaded_build_tools) {
        Some(dir) => dir,
        None => tools::newest_version_dir(&sdk()?.join("build-tools"))?,
    };
    let android_jar = match opts.android_jar.clone().or(downloaded_jar) {
        Some(jar) => jar,
        None => sdk()?
            .join("platforms")
            .join("android-34")
            .join("android.jar"),
    };
    if !android_jar.is_file() {
        anyhow::bail!(
            "missing {}: run `cargo xtask toolchain --accept-android-sdk-license`, install Android 14 (API 34) \
             in Android Studio, or pass --android-jar",
            android_jar.display()
        );
    }
    bin(&build_tools, "aapt2")
        .context("build-tools not found: run `cargo xtask toolchain` or pass --build-tools")?;
    Ok((jdk, build_tools, android_jar))
}
