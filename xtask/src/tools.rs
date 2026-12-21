//! Finding the JDK and Android SDK, and running their tools.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

/// The repository's top folder. `CARGO_MANIFEST_DIR` is baked in at compile time and
/// points at xtask/, so this works whichever folder `cargo xtask` was run from.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask/ has a parent folder")
        .to_path_buf()
}

/// A tool inside `dir`, with the file ending it has on this system: `aapt2.exe` and
/// `apksigner.bat` on Windows, plain `aapt2` and `apksigner` elsewhere.
pub fn bin(dir: &Path, name: &str) -> Result<PathBuf> {
    let candidates = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.bat")]
    } else {
        vec![name.to_string()]
    };
    candidates
        .iter()
        .map(|file| dir.join(file))
        .find(|path| path.is_file())
        .with_context(|| format!("{name} isn't in {}", dir.display()))
}

/// The JDK and the environment every tool runs with.
pub struct Env {
    pub jdk: PathBuf,
    vars: Vec<(&'static str, OsString)>,
}

impl Env {
    /// `jdk` must contain `bin/javac`. Its `bin` goes first on PATH and it becomes
    /// JAVA_HOME, so `keytool`, `d8` and `apksigner` all use the same Java.
    pub fn new(jdk: PathBuf) -> Result<Self> {
        let java_bin = jdk.join("bin");
        bin(&java_bin, "javac").context("that folder isn't a JDK (no bin/javac)")?;
        let old_path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            std::iter::once(java_bin).chain(std::env::split_paths(&old_path)),
        )?;
        let vars = vec![("JAVA_HOME", jdk.clone().into_os_string()), ("PATH", path)];
        Ok(Self { jdk, vars })
    }

    /// Adds a variable for every command run from now on. (Edition 2024 made
    /// `std::env::set_var` unsafe, because other threads may read the environment at
    /// the same time; setting it per command with `Command::env` avoids that.)
    pub fn set(&mut self, key: &'static str, value: impl Into<OsString>) {
        self.vars.push((key, value.into()));
    }

    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.envs(self.vars.iter().map(|(k, v)| (k, v)));
        cmd
    }

    pub fn java_tool(&self, name: &str) -> Result<PathBuf> {
        bin(&self.jdk.join("bin"), name)
    }
}

/// Runs a command and fails with `what` if it exits with an error. `status()` returns
/// `Ok` even for a non-zero exit code, so the code has to be checked separately.
pub fn run(cmd: &mut Command, what: &str) -> Result<()> {
    let status = cmd
        .status()
        .with_context(|| format!("couldn't start {what} ({:?})", cmd.get_program()))?;
    if !status.success() {
        bail!("{what} failed ({status})");
    }
    Ok(())
}

/// Like `run`, but keeps the command's output to itself unless it fails.
pub fn run_quiet(cmd: &mut Command, what: &str) -> Result<()> {
    let output = cmd
        .output()
        .with_context(|| format!("couldn't start {what} ({:?})", cmd.get_program()))?;
    if !output.status.success() {
        eprint!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        bail!("{what} failed ({})", output.status);
    }
    Ok(())
}

/// The Android SDK: `--sdk`, then ANDROID_HOME, then where Android Studio puts it.
pub fn android_sdk(arg: Option<PathBuf>) -> Result<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_default();
    let default = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Android").join("Sdk"))
    } else if cfg!(target_os = "macos") {
        Some(home.join("Library/Android/sdk"))
    } else {
        Some(home.join("Android/Sdk"))
    };
    if let Some(dir) = arg {
        ensure!(dir.is_dir(), "--sdk {} isn't a folder", dir.display());
        return Ok(dir);
    }
    // Each place in turn: a stale ANDROID_HOME mustn't hide a real SDK further down.
    ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .map(|var| std::env::var_os(var).map(PathBuf::from))
        .chain([default])
        .flatten()
        .find(|p| p.is_dir())
        .context(
            "no Android SDK found: install it with Android Studio, set ANDROID_HOME or pass --sdk",
        )
}

/// A JDK: `--jdk`, then JAVA_HOME, then the one inside Android Studio.
pub fn jdk(arg: Option<PathBuf>) -> Result<PathBuf> {
    let studio = if cfg!(windows) {
        std::env::var_os("ProgramFiles").map(|p| {
            PathBuf::from(p)
                .join("Android")
                .join("Android Studio")
                .join("jbr")
        })
    } else if cfg!(target_os = "macos") {
        Some(PathBuf::from(
            "/Applications/Android Studio.app/Contents/jbr/Contents/Home",
        ))
    } else {
        None
    };
    let is_jdk = |p: &Path| bin(&p.join("bin"), "javac").is_ok();
    if let Some(dir) = arg {
        ensure!(is_jdk(&dir), "--jdk {} has no bin/javac", dir.display());
        return Ok(dir);
    }
    // Each place in turn: a JAVA_HOME left over from an uninstalled Java mustn't hide
    // Android Studio's.
    [std::env::var_os("JAVA_HOME").map(PathBuf::from), studio]
        .into_iter()
        .flatten()
        .find(|p| is_jdk(p))
        .context("no JDK found: install Android Studio, set JAVA_HOME or pass --jdk")
}

/// A sort key for a versioned name such as `36.0.0`, `28.2.13676358` or
/// `jdk-17.0.21+9`: its numbers, compared as numbers, so 36.0.0 beats 9.0.0. A dash
/// after the number marks a preview (`36.0.0-rc5`), which ranks below the release.
pub fn version_key(name: &str) -> (Vec<u64>, bool) {
    let from_number = name.trim_start_matches(|c: char| !c.is_ascii_digit());
    let (release, preview) = match from_number.split_once('-') {
        Some((release, _)) => (release, true),
        None => (from_number, false),
    };
    let numbers = release
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|part| part.parse().ok())
        .collect();
    (numbers, !preview)
}

/// The subfolder of `dir` with the highest version in its name, such as the newest
/// `build-tools/36.0.0` or `ndk/28.2.13676358`.
pub fn newest_version_dir(dir: &Path) -> Result<PathBuf> {
    fs::read_dir(dir)
        .with_context(|| format!("can't read {}", dir.display()))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .max_by_key(|entry| version_key(&entry.file_name().to_string_lossy()))
        .map(|entry| entry.path())
        .with_context(|| format!("{} is empty", dir.display()))
}

/// Deletes `dir` if it's there and makes it again, empty.
pub fn fresh_dir(dir: &Path) -> Result<()> {
    if dir.exists() {
        fs::remove_dir_all(dir).with_context(|| format!("can't clear {}", dir.display()))?;
    }
    fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))
}

/// Every file under `dir` whose name ends in `ext`, sorted so builds are repeatable
/// (`read_dir` returns files in no particular order).
pub fn files_with_ext(dir: &Path, ext: &str) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in
            fs::read_dir(&current).with_context(|| format!("can't read {}", current.display()))?
        {
            let path = entry?.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|e| e == ext) {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Copies `from` into `to`, leaving out the top-level folders named in `skip`.
pub fn copy_dir(from: &Path, to: &Path, skip: &[&str]) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from).with_context(|| format!("can't read {}", from.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        if skip.iter().any(|s| name == **s) {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        if src.is_dir() {
            copy_dir(&src, &dst, &[])?;
        } else {
            fs::copy(&src, &dst).with_context(|| format!("can't copy {}", src.display()))?;
        }
    }
    Ok(())
}

/// "Built: <path> (2,097 KB)", the size rounded to whole kilobytes, with thousands
/// separators.
pub fn report_built(apk: &Path) -> Result<()> {
    let kb = ((fs::metadata(apk)?.len() + 512) / 1024).to_string();
    let mut grouped = String::new();
    for (i, digit) in kb.chars().enumerate() {
        if i > 0 && (kb.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    println!("Built: {} ({grouped} KB)", apk.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::version_key;

    #[test]
    fn versions_compare_as_numbers() {
        assert!(version_key("36.0.0") > version_key("9.0.0"));
        assert!(version_key("36.0.0") > version_key("36.0.0-rc5"));
        assert!(version_key("36.0.0-rc5") > version_key("35.0.1"));
        assert!(version_key("28.2.13676358") > version_key("28.0.12433566"));
        assert!(version_key("jdk-21.0.1+12") > version_key("jdk-17.0.21+9"));
    }
}
