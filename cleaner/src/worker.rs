//! A background thread that owns the ADB connection. The UI sends it `Cmd`s and gets
//! `Event`s back, so the screen never freezes while the TV works.
//!
//! The connection lives only on this thread, so it needs no lock: ownership moves into
//! the thread's closure, and the channels are the only way in or out.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use anyhow::{Context, Result, anyhow};

use crate::adb::{AdbConnection, ConnectStage};
use crate::adbkey::AdbKey;
use crate::scan::{self, Shell, Snapshot};
use crate::{dns, launcher};

/// What differs between the TV and the PC test harness.
#[derive(Clone)]
pub struct Platform {
    /// adbd's address. On the TV that's its own `127.0.0.1:5555`.
    pub adb_addr: String,
    /// Where the ADB key is kept between runs.
    pub data_dir: PathBuf,
    /// The bundled BlackOut Launcher APK, if this build has one.
    pub launcher_apk: Option<Arc<[u8]>>,
    /// Called after every event, to wake the UI up.
    pub wake: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Debug, Clone)]
pub enum Cmd {
    Connect,
    Scan,
    /// Runs shell commands one by one, then rescans. `label` is what the user pressed.
    Run { label: String, commands: Vec<String> },
    /// Opens a settings screen on the TV. Changes nothing, so no rescan.
    Open { label: String, command: String },
    SetDns(&'static str),
    DnsOff,
    TestDns,
    InstallLauncher,
    RemoveLauncher,
    LauncherScreensaver(bool),
    OpenLauncher,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Conn {
    Disconnected,
    Connecting,
    /// The TV is showing "Allow USB debugging?".
    WaitingForApproval,
    Connected,
    Failed(String),
}

#[derive(Debug)]
pub enum Event {
    Conn(Conn),
    Busy(Option<String>),
    Snapshot(Box<Snapshot>),
    /// The outcome of an action, shown to the user. `ok == false` means it failed.
    Done { ok: bool, message: String },
}

pub struct Worker {
    pub tx: Sender<Cmd>,
    pub rx: Receiver<Event>,
}

pub fn start(platform: Platform) -> Worker {
    let (cmd_tx, cmd_rx) = channel::<Cmd>();
    let (ev_tx, ev_rx) = channel::<Event>();
    thread::Builder::new()
        .name("adb-worker".into())
        .spawn(move || run(platform, cmd_rx, ev_tx))
        .expect("spawning the worker thread");
    Worker { tx: cmd_tx, rx: ev_rx }
}

fn run(platform: Platform, rx: Receiver<Cmd>, tx: Sender<Event>) {
    let send = |e: Event| {
        let _ = tx.send(e);
        (platform.wake)();
    };
    // Loaded on the first connect and kept: it never changes while the app runs.
    let mut key: Option<AdbKey> = None;
    let mut conn: Option<AdbConnection> = None;

    for cmd in rx {
        if matches!(cmd, Cmd::Connect) {
            conn = None;
        }
        if conn.is_none() {
            send(Event::Conn(Conn::Connecting));
            match connect(&platform, &mut key, &send) {
                Ok(c) => {
                    conn = Some(c);
                    send(Event::Conn(Conn::Connected));
                }
                Err(e) => {
                    send(Event::Conn(Conn::Failed(format!("{e:#}"))));
                    continue;
                }
            }
        }
        let Some(c) = conn.as_mut() else { continue };
        let result = match cmd {
            // A fresh connection always starts with a full scan.
            Cmd::Connect => scan(c, &send),
            cmd => handle(c, &platform, cmd, &send),
        };
        // Whatever happened, the action is over. Every button is ignored while the app is
        // busy, so a busy state left behind would lock the whole app until a restart.
        send(Event::Busy(None));
        if let Err(e) = result {
            if e.is::<DebuggingOff>() {
                conn = None;
                continue;
            }
            send(Event::Done { ok: false, message: format!("{e:#}") });
            // A socket error means the connection is gone; the next command reconnects.
            if e.chain().any(|cause| cause.is::<std::io::Error>()) {
                conn = None;
                send(Event::Conn(Conn::Disconnected));
            }
        }
    }
}

/// Marks the deliberate disconnect after turning debugging off.
#[derive(Debug)]
struct DebuggingOff;

impl std::fmt::Display for DebuggingOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("debugging turned off")
    }
}

impl std::error::Error for DebuggingOff {}

fn connect(platform: &Platform, key: &mut Option<AdbKey>, send: &dyn Fn(Event)) -> Result<AdbConnection> {
    // Taken out of the slot and put back, rather than borrowed, so a key that failed to
    // load simply leaves the slot empty for the next try.
    let k = match key.take() {
        Some(k) => k,
        None => AdbKey::load_or_create(&platform.data_dir.join("adbkey.pk8"))?,
    };
    let mut on_stage = |s: ConnectStage| match s {
        ConnectStage::WaitingForApproval => send(Event::Conn(Conn::WaitingForApproval)),
    };
    let result = AdbConnection::connect(&platform.adb_addr, &k, "BlackOut Cleaner", &mut on_stage);
    *key = Some(k);
    result
}

/// Scans the TV and sends the result. An error goes back to `run` like any other, so a
/// connection that died mid-scan is dropped instead of being used again.
fn scan(c: &mut AdbConnection, send: &dyn Fn(Event)) -> Result<()> {
    send(Event::Busy(Some("Scanning the whole TV...".into())));
    let snapshot = scan::scan(c).context("Scan failed")?;
    send(Event::Snapshot(Box::new(snapshot)));
    Ok(())
}

fn handle(c: &mut AdbConnection, platform: &Platform, cmd: Cmd, send: &dyn Fn(Event)) -> Result<()> {
    let busy = |s: &str| send(Event::Busy(Some(s.to_string())));
    let done = |ok: bool, m: String| send(Event::Done { ok, message: m });
    match cmd {
        Cmd::Connect => unreachable!("handled in run"),
        Cmd::Scan => {}
        Cmd::Run { label, commands } => {
            busy(&format!("{label}..."));
            let mut failures = Vec::new();
            for command in &commands {
                if command == scan::DISABLE_DEBUGGING {
                    // adbd stops before it can answer, so a dropped connection is success.
                    let _ = c.sh(command);
                    send(Event::Busy(None));
                    send(Event::Conn(Conn::Failed(
                        "Debugging is off, so BlackOut Cleaner can't make changes until you turn \
                         Network debugging back on."
                            .into(),
                    )));
                    return Err(anyhow!(DebuggingOff));
                }
                let out = c.sh(command)?;
                log::info!("$ {command}\n{out}");
                if !scan::pm_succeeded(command, &out) {
                    failures.push(format!("{}: {}", scan::short_command(command), out.trim()));
                }
            }
            if failures.is_empty() {
                done(true, format!("{label}: done"));
            } else {
                let hint = if failures.iter().any(|f| f.contains("only root can delete")) {
                    "\nThis Android version only lets root remove apps that came with the TV. Use Disable instead."
                } else {
                    ""
                };
                done(false, format!("{label}: {} step(s) failed{hint}\n{}", failures.len(), failures.join("\n")));
            }
        }
        Cmd::SetDns(host) => {
            busy(&format!("Switching DNS to {host} and testing it..."));
            let r = dns::enable(c, host)?;
            let blocks_ads = dns::PROVIDERS.iter().any(|p| p.host == host && p.blocks_ads);
            let what = if blocks_ads { "Ad blocking" } else { "Encrypted DNS" };
            done(
                r.internet_ok && (!blocks_ads || r.ads_blocked > 0),
                format!("{what} on with {host}. {}", r.summary()),
            );
        }
        Cmd::Open { label, command } => {
            busy(&format!("{label}..."));
            let out = c.sh(&command)?;
            if !scan::pm_succeeded(&command, &out) {
                done(false, out.trim().trim_start_matches("Failure: ").to_string());
            }
            return Ok(()); // a settings screen opened; nothing changed yet
        }
        Cmd::DnsOff => {
            busy("Turning ad-blocking DNS off...");
            dns::disable(c)?;
            done(true, "Ad-blocking DNS is off. The TV uses its network's DNS again.".into());
        }
        Cmd::TestDns => {
            busy("Testing DNS...");
            let r = dns::test(c)?;
            done(r.internet_ok, r.summary());
            return Ok(()); // nothing changed, no rescan
        }
        Cmd::InstallLauncher => {
            busy("Installing BlackOut Launcher...");
            let apk = platform
                .launcher_apk
                .as_deref()
                .ok_or_else(|| anyhow!("the launcher APK isn't bundled in this build"))?;
            let steps = launcher::install(c, apk)?;
            done(true, steps.join("\n"));
        }
        Cmd::RemoveLauncher => {
            busy("Removing BlackOut Launcher...");
            launcher::remove(c)?;
            done(true, "BlackOut Launcher removed. Google TV's home screen is back.".into());
        }
        Cmd::LauncherScreensaver(on) => {
            launcher::set_screensaver(c, on)?;
            done(true, format!("BlackOut screensaver {}", if on { "on" } else { "off" }));
        }
        Cmd::OpenLauncher => {
            launcher::open(c)?;
            return Ok(());
        }
    }
    scan(c, send)
}
