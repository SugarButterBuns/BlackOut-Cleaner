//! Signing keys, and aligning and signing APKs.

use std::fs;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::tools::{Env, bin, run, run_quiet};

/// A signing key in `<app>/signing/`, made on the first build and reused after that.
/// Android installs an update only if it's signed with the same key, so this folder
/// must be kept private and backed up. It's git-ignored.
pub struct Key {
    pub keystore: PathBuf,
    pub password_file: PathBuf,
}

impl Key {
    /// Finds the key in `signing_dir`, or makes one: a 2048-bit RSA key valid for about
    /// 27 years, with a random 24-character password saved next to it.
    pub fn load_or_create(
        env: &Env,
        signing_dir: &Path,
        file: &str,
        alias: &str,
        name: &str,
    ) -> Result<Self> {
        let key = Self {
            keystore: signing_dir.join(file),
            password_file: signing_dir.join("password.txt"),
        };
        if !key.keystore.exists() {
            fs::create_dir_all(signing_dir)?;
            write_private(&key.password_file, &random_password())?;
            run(
                env.command(env.java_tool("keytool")?)
                    .args(["-genkeypair", "-keystore"])
                    .arg(&key.keystore)
                    .args([
                        "-alias",
                        alias,
                        "-keyalg",
                        "RSA",
                        "-keysize",
                        "2048",
                        "-validity",
                        "10000",
                    ])
                    // `:file` reads the password from the file, so it's never on a
                    // command line, where other programs could see it.
                    .arg("-storepass:file")
                    .arg(&key.password_file)
                    .arg("-keypass:file")
                    .arg(&key.password_file)
                    .arg("-dname")
                    .arg(format!("CN={name}"))
                    .stdout(std::process::Stdio::null()),
                "keytool",
            )?;
            println!(
                "Made a new signing key: {}. Keep it private and backed up.",
                key.keystore.display()
            );
        }
        Ok(key)
    }
}

/// Writes a file only its owner can read (on macOS and Linux; Windows user folders are
/// private already).
fn write_private(path: &Path, contents: &str) -> Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, contents.as_bytes())?;
    Ok(())
}

/// Aligns `unsigned` with zipalign and signs it into `out`, then checks the signature.
/// The password goes to apksigner as `file:<path>`, so it never appears on a command
/// line: on Windows apksigner is a .bat file, and cmd.exe treats some characters in
/// arguments specially.
pub fn align_and_sign(
    env: &Env,
    build_tools: &Path,
    key: &Key,
    unsigned: &Path,
    out: &Path,
) -> Result<()> {
    let aligned = unsigned.with_extension("aligned.apk");
    run(
        env.command(bin(build_tools, "zipalign")?)
            .args(["-p", "-f", "4"])
            .arg(unsigned)
            .arg(&aligned),
        "zipalign",
    )?;
    let apksigner = bin(build_tools, "apksigner")?;
    let mut ks_pass = std::ffi::OsString::from("file:");
    ks_pass.push(&key.password_file);
    // Quiet, because newer Java prints warnings about apksigner's own code on every run.
    run_quiet(
        env.command(&apksigner)
            .args(["sign", "--ks"])
            .arg(&key.keystore)
            .arg("--ks-pass")
            .arg(ks_pass)
            .arg("--out")
            .arg(out)
            .arg(&aligned),
        "apksigner sign",
    )?;
    run_quiet(
        env.command(&apksigner).arg("verify").arg(out),
        "apksigner verify",
    )?;
    fs::remove_file(&aligned)?;
    // apksigner also writes an .idsig file, used only for incremental installs.
    let _ = fs::remove_file(out.with_extension("apk.idsig"));
    Ok(())
}

/// 24 different letters and digits in a random order.
///
/// std has no random number generator, but `RandomState` (the hasher behind
/// `HashMap`) is seeded with random keys from the operating system, so hashing a
/// counter with it gives numbers nobody can predict. That's plenty for a password that
/// only ever sits next to the key on your own PC.
fn random_password() -> String {
    let mut pool: Vec<u8> = (b'0'..=b'9')
        .chain(b'A'..=b'Z')
        .chain(b'a'..=b'z')
        .collect();
    let state = RandomState::new();
    // Fisher-Yates shuffle: every order is equally likely.
    for i in (1..pool.len()).rev() {
        let mut hasher = state.build_hasher();
        hasher.write_usize(i);
        let j = (hasher.finish() % (i as u64 + 1)) as usize;
        pool.swap(i, j);
    }
    pool.truncate(24);
    String::from_utf8(pool).expect("letters and digits are ASCII")
}

#[cfg(test)]
mod tests {
    #[test]
    fn password_is_24_different_letters_and_digits() {
        let p = super::random_password();
        assert_eq!(p.len(), 24);
        assert!(p.bytes().all(|b| b.is_ascii_alphanumeric()));
        let mut unique: Vec<u8> = p.bytes().collect();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), 24);
        assert_ne!(p, super::random_password());
    }
}
