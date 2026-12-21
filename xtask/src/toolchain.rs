//! `cargo xtask toolchain --accept-android-sdk-license`: downloads what the launcher
//! build needs into toolchain/ (about 300 MB download, 600 MB unpacked):
//!
//! - Eclipse Temurin JDK 17                  (api.adoptium.net)
//! - Android SDK build-tools 34.0.0          (dl.google.com)
//! - Android SDK platform 34                 (dl.google.com)
//!
//! The two Android packages are covered by the Android SDK License:
//! https://developer.android.com/studio/terms
//!
//! Downloads go through `curl`, which comes with Windows 10 and later, macOS and most
//! Linux systems. Every file is checked against its published checksum before it's
//! unpacked.

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use sha1::Digest;

use crate::tools::{self, run};
use crate::zip;

const LICENSE: &str = "https://developer.android.com/studio/terms";

enum Hash {
    Sha1(&'static str),
    Sha256(String),
}

pub fn download(accept_license: bool) -> Result<()> {
    if !accept_license {
        bail!("read {LICENSE}, then run again with --accept-android-sdk-license");
    }
    let (adoptium_os, google_os, build_tools_sha1) = match std::env::consts::OS {
        "windows" => (
            "windows",
            "windows",
            "62cfde1b6fcc3ad12a4d2ba1b537e752768bfd47",
        ),
        "linux" => ("linux", "linux", "d6d58e0c6925a9e4d9a541e84cd1f405c2f9d2a9"),
        "macos" => ("mac", "macosx", "00e1301387028f33753e38274401694e1a27c62f"),
        other => {
            bail!("no toolchain download for {other}: install a JDK and the Android SDK yourself")
        }
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        other => bail!("no JDK download for {other} processors"),
    };

    let tc = tools::repo_root().join("toolchain");
    fs::create_dir_all(&tc)?;

    // Ask Adoptium for the newest JDK 17 build for this system.
    let api = format!(
        "https://api.adoptium.net/v3/assets/latest/17/hotspot?architecture={arch}&image_type=jdk&os={adoptium_os}&vendor=eclipse"
    );
    let listing: serde_json::Value =
        serde_json::from_slice(&fetch(&api)?).context("Adoptium's answer isn't JSON")?;
    let package_type = if cfg!(windows) { ".zip" } else { ".tar.gz" };
    let jdk = listing
        .as_array()
        .into_iter()
        .flatten()
        .map(|asset| &asset["binary"]["package"])
        .find(|p| {
            p["name"]
                .as_str()
                .is_some_and(|n| n.ends_with(package_type))
        })
        .context("Adoptium has no JDK 17 for this system")?;
    let (jdk_url, jdk_sha256) = match (jdk["link"].as_str(), jdk["checksum"].as_str()) {
        (Some(link), Some(sum)) => (link.to_string(), sum.to_string()),
        _ => bail!("Adoptium's answer has no download link or checksum"),
    };

    let downloads = [
        (
            jdk_url,
            format!("jdk{package_type}"),
            Hash::Sha256(jdk_sha256),
        ),
        (
            format!("https://dl.google.com/android/repository/build-tools_r34-{google_os}.zip"),
            "build-tools.zip".to_string(),
            Hash::Sha1(build_tools_sha1),
        ),
        (
            "https://dl.google.com/android/repository/platform-34-ext7_r03.zip".to_string(),
            "platform.zip".to_string(),
            Hash::Sha1("1f2e9478d6a7601425ceaa553311dc43191f103d"),
        ),
    ];
    for (url, name, expected) in downloads {
        let archive = tc.join(&name);
        println!("Downloading {url}");
        run(
            Command::new("curl")
                .args(["-fL", "--retry", "2", "-o"])
                .arg(&archive)
                .arg(&url),
            "curl",
        )?;
        let data = fs::read(&archive)?;
        let (actual, wanted) = match &expected {
            Hash::Sha1(sum) => (hex(&sha1::Sha1::digest(&data)), sum.to_string()),
            Hash::Sha256(sum) => (hex(&sha2::Sha256::digest(&data)), sum.to_lowercase()),
        };
        if actual != wanted {
            fs::remove_file(&archive)?;
            bail!("checksum mismatch for {name}: the download is damaged or was changed");
        }
        unpack(&archive, &tc)?;
        fs::remove_file(&archive)?;
    }
    println!("Toolchain ready in {}", tc.display());
    Ok(())
}

/// Downloads `url` and returns its contents.
fn fetch(url: &str) -> Result<Vec<u8>> {
    let output = Command::new("curl")
        .args(["-fsSL", "--retry", "2", url])
        .output()
        .context("couldn't run curl")?;
    ensure!(
        output.status.success(),
        "couldn't download {url}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(output.stdout)
}

/// Unpacks a .zip with src/zip.rs, or a .tar.gz with the system's `tar`.
fn unpack(archive: &Path, into: &Path) -> Result<()> {
    if archive.extension().is_some_and(|e| e == "zip") {
        zip::Archive::open(archive)?.extract_all(into)
    } else {
        run(
            Command::new("tar")
                .arg("-xzf")
                .arg(archive)
                .arg("-C")
                .arg(into),
            "tar",
        )
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
