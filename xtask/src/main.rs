//! Build tasks for this repository, run as `cargo xtask <task>` from its top folder.
//! (`cargo xtask` is an alias in .cargo/config.toml for running this program.)

mod cleaner;
mod launcher;
mod sign;
mod toolchain;
mod tools;
mod zip;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};

const USAGE: &str = "\
Usage: cargo xtask <task> [options]

Tasks:
  cleaner     Build BlackOut Cleaner into cleaner/out/
                --emulator          also build x86_64, for the Android emulator
                --abis A,B          only these CPU types (default arm64-v8a,armeabi-v7a)
                --sdk DIR           Android SDK (default: ANDROID_HOME, or Android Studio's)
                --jdk DIR           JDK (default: JAVA_HOME, or Android Studio's)
  launcher    Build BlackOut Launcher into launcher/out/
                --no-picture        leave out res/raw/ (your screensaver picture) and
                                    build into launcher/out-plain/ instead
                --jdk DIR           JDK 17
                --build-tools DIR   Android build-tools
                --android-jar FILE  android.jar from the API 34 platform
                --sdk DIR           Android SDK, for build-tools and android.jar
              (default: toolchain/, then JAVA_HOME and the Android SDK)
  toolchain   Download JDK 17, build-tools 34 and platform 34 into toolchain/
                --accept-android-sdk-license   after reading
                                               https://developer.android.com/studio/terms
";

fn main() -> ExitCode {
    match run_task(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // `{:#}` prints the whole chain of context: "aapt2 link failed: ...".
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

enum Task {
    Cleaner,
    Launcher,
    Toolchain,
}

fn run_task(args: Vec<String>) -> Result<()> {
    let mut args = args.into_iter();
    let Some(name) = args.next() else {
        print!("{USAGE}");
        return Ok(());
    };
    // Each task, with the switches (no value) and options (one value) it takes. An
    // unknown task is reported before its options are looked at.
    let (task, switches, valued): (Task, &[&str], &[&str]) = match name.as_str() {
        "cleaner" => (
            Task::Cleaner,
            &["--emulator"],
            &["--sdk", "--jdk", "--abis"],
        ),
        "launcher" => (
            Task::Launcher,
            &["--no-picture"],
            &["--jdk", "--build-tools", "--android-jar", "--sdk"],
        ),
        "toolchain" => (Task::Toolchain, &["--accept-android-sdk-license"], &[]),
        "help" | "-h" | "--help" => {
            print!("{USAGE}");
            return Ok(());
        }
        other => bail!("unknown task {other:?}\n\n{USAGE}"),
    };
    let options = Options::parse(args, switches, valued)?;
    match task {
        Task::Cleaner => {
            let mut opts = cleaner::Options {
                sdk: options.path("--sdk"),
                jdk: options.path("--jdk"),
                emulator: options.switch("--emulator"),
                ..Default::default()
            };
            if let Some(abis) = options.value("--abis") {
                opts.abis = abis
                    .split(',')
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(String::from)
                    .collect();
                ensure!(
                    !opts.abis.is_empty(),
                    "--abis needs at least one CPU type, such as arm64-v8a"
                );
            }
            cleaner::build(opts)
        }
        Task::Launcher => {
            let opts = launcher::Options {
                no_picture: options.switch("--no-picture"),
                jdk: options.path("--jdk"),
                sdk: options.path("--sdk"),
                build_tools: options.path("--build-tools"),
                android_jar: options.path("--android-jar"),
            };
            launcher::build(opts).map(|_| ())
        }
        Task::Toolchain => toolchain::download(options.switch("--accept-android-sdk-license")),
    }
}

/// The options given after the task: `--switch`, `--name value` or `--name=value`.
/// Anything the task doesn't take is refused, and so is an option given twice, so a
/// mistake is reported instead of being silently ignored.
#[derive(Default)]
struct Options {
    switches: Vec<String>,
    values: Vec<(String, String)>,
}

impl Options {
    fn parse(
        mut args: impl Iterator<Item = String>,
        switches: &[&str],
        valued: &[&str],
    ) -> Result<Self> {
        let mut parsed = Self::default();
        while let Some(arg) = args.next() {
            let (name, inline_value) = match arg.split_once('=') {
                Some((name, value)) => (name.to_string(), Some(value.to_string())),
                None => (arg, None),
            };
            ensure!(
                !parsed.switches.contains(&name) && !parsed.values.iter().any(|(n, _)| *n == name),
                "{name} is given twice"
            );
            if switches.contains(&name.as_str()) {
                ensure!(inline_value.is_none(), "{name} doesn't take a value");
                parsed.switches.push(name);
            } else if valued.contains(&name.as_str()) {
                let value = match inline_value {
                    Some(value) => value,
                    None => args
                        .next()
                        .with_context(|| format!("{name} needs a value"))?,
                };
                parsed.values.push((name, value));
            } else {
                bail!("unknown option {name:?} for this task\n\n{USAGE}");
            }
        }
        Ok(parsed)
    }

    fn switch(&self, name: &str) -> bool {
        self.switches.iter().any(|s| s == name)
    }

    fn value(&self, name: &str) -> Option<String> {
        self.values
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        self.value(name).map(PathBuf::from)
    }
}
