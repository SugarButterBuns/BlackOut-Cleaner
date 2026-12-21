//! Reads the TV's state through the ADB shell: every package, privacy-related settings,
//! granted permissions, accessibility services, Private DNS and the launcher.
//!
//! Parsing is split from running commands, so the parsers are unit-tested on the PC
//! against real output captured from a Google TV.

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Result, bail};

use crate::catalog::{self, Entry, Kind, Signals, Verdict};
use crate::dns;
use crate::launcher;

/// Anything that can run shell commands on the TV.
pub trait Shell {
    fn sh(&mut self, command: &str) -> Result<String>;
    fn install_apk(&mut self, apk: &[u8]) -> Result<String>;
}

impl Shell for crate::adb::AdbConnection {
    fn sh(&mut self, command: &str) -> Result<String> {
        self.shell(command)
    }
    fn install_apk(&mut self, apk: &[u8]) -> Result<String> {
        crate::adb::AdbConnection::install_apk(self, apk)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppState {
    Installed,
    Disabled,
    /// Uninstalled for the TV's user; the factory copy is still on the system partition,
    /// so it can be restored.
    Removed,
}

#[derive(Debug, Clone)]
pub struct App {
    pub package: String,
    pub state: AppState,
    /// Came with the TV (on a read-only partition), as opposed to installed by the user.
    pub system: bool,
    /// Memory used by its running processes right now, in KB.
    pub rss_kb: u64,
    pub verdict: Verdict,
    pub entry: Option<&'static Entry>,
    /// What it does, or why it's protected.
    pub about: &'static str,
}

impl App {
    pub fn name(&self) -> String {
        match self.entry {
            Some(e) => e.name.to_string(),
            None => readable_name(&self.package),
        }
    }
    pub fn kind(&self) -> Option<Kind> {
        self.entry.map(|e| e.kind)
    }
    pub fn removable(&self) -> bool {
        self.verdict != Verdict::Protected
    }
}

/// `com.example.tv.coolplayer` -> `Coolplayer`
fn readable_name(package: &str) -> String {
    const GENERIC: &[&str] = &[
        "tv", "atv", "android", "app", "apps", "beta", "free", "pro", "mobile", "client", "release",
        "google", "com", "org", "net",
    ];
    let last = package
        .rsplit('.')
        .find(|p| p.len() > 2 && !GENERIC.contains(p))
        .unwrap_or(package);
    let mut c = last.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => package.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Good,
    Concern,
    Info,
}

/// A button on a privacy row: runs `commands` one at a time.
#[derive(Debug, Clone)]
pub struct Fix {
    pub label: String,
    pub commands: Vec<String>,
    /// Shown in a confirmation dialog first, if set.
    pub confirm: Option<String>,
    /// Only opens a settings screen: nothing changes, so no rescan afterwards.
    pub opens_screen: bool,
}

impl Fix {
    fn new(label: &str, commands: &[&str]) -> Self {
        Self {
            label: label.into(),
            commands: commands.iter().map(|c| c.to_string()).collect(),
            confirm: None,
            opens_screen: false,
        }
    }
    /// Opens the first of `actions` that leads to a real settings screen.
    fn open(label: &str, actions: &[&str]) -> Self {
        Self { opens_screen: true, ..Self::new(label, &[&open_screen_command(actions)]) }
    }
    fn confirm(mut self, text: &str) -> Self {
        self.confirm = Some(text.into());
        self
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub section: &'static str,
    pub title: String,
    pub detail: String,
    pub status: Status,
    pub fixes: Vec<Fix>,
}

#[derive(Debug, Clone, Default)]
pub struct DeviceInfo {
    pub maker: String,
    pub model: String,
    pub android: String,
    pub sdk: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub device: DeviceInfo,
    pub apps: Vec<App>,
    pub checks: Vec<Check>,
    pub dns: dns::DnsStatus,
    pub launcher: launcher::LauncherStatus,
}

impl Snapshot {
    pub fn concerns(&self) -> usize {
        self.checks.iter().filter(|c| c.status == Status::Concern).count()
    }
    pub fn bloat_installed(&self, verdict: Verdict) -> impl Iterator<Item = &App> {
        self.apps
            .iter()
            .filter(move |a| a.verdict == verdict && a.state != AppState::Removed)
    }
}

pub fn scan(sh: &mut dyn Shell) -> Result<Snapshot> {
    let device = scan_device(sh)?;
    let apps = scan_apps(sh)?;
    let mut checks = Vec::new();
    privacy_checks(sh, &apps, &mut checks)?;
    let dns = dns::read_status(sh)?;
    let launcher = launcher::read_status(sh)?;
    Ok(Snapshot { device, apps, checks, dns, launcher })
}

fn scan_device(sh: &mut dyn Shell) -> Result<DeviceInfo> {
    let out = sh.sh(
        "getprop ro.product.manufacturer; getprop ro.product.model; \
         getprop ro.build.version.release; getprop ro.build.version.sdk",
    )?;
    let mut lines = out.lines().map(str::trim);
    Ok(DeviceInfo {
        maker: lines.next().unwrap_or_default().to_string(),
        model: lines.next().unwrap_or_default().to_string(),
        android: lines.next().unwrap_or_default().to_string(),
        sdk: lines.next().and_then(|s| s.parse().ok()).unwrap_or(0),
    })
}

// ---------------------------------------------------------------- apps

pub fn scan_apps(sh: &mut dyn Shell) -> Result<Vec<App>> {
    // -u includes packages uninstalled for the user but still on the system partition.
    let every = parse_package_list(&sh.sh("pm list packages -u")?);
    let installed: HashSet<String> = parse_package_list(&sh.sh("pm list packages --user 0")?).into_iter().collect();
    let disabled: HashSet<String> = parse_package_list(&sh.sh("pm list packages -d --user 0")?).into_iter().collect();
    let system: HashSet<String> = parse_package_list(&sh.sh("pm list packages -s -u")?).into_iter().collect();
    // Every TV has hundreds of factory packages. An empty list means `pm` failed, and
    // then every package would look user-installed and lose its protection.
    if system.is_empty() {
        bail!("the TV didn't list its system apps, so nothing could be judged safely");
    }
    let rss = parse_ps(&sh.sh("ps -A -o RSS,NAME")?);
    let details = parse_package_details(&sh.sh(
        "dumpsys package packages | grep -E '^  Package \\[|^Hidden system packages|^    (appId|userId|sharedUser|codePath|flags)='",
    )?);
    let in_use = parse_in_use(&sh.sh(
        "settings get secure default_input_method; settings get secure enabled_accessibility_services; \
         settings get secure screensaver_components; \
         for r in HOME BROWSER ASSISTANT; do cmd role get-role-holders android.app.role.$r; done",
    )?);
    Ok(build_apps(every, &installed, &disabled, &system, &rss, &details, &in_use))
}

/// What `dumpsys package` says about one package.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub app_id: Option<u32>,
    pub shared_user: Option<String>,
    pub code_path: Option<String>,
    pub persistent: bool,
    pub has_code: bool,
}

/// Parses the filtered `dumpsys package packages` output. Only the first section counts:
/// "Hidden system packages" lists the factory copies of updated apps.
pub fn parse_package_details(out: &str) -> HashMap<String, Details> {
    let mut map: HashMap<String, Details> = HashMap::new();
    let mut current: Option<String> = None;
    for line in out.lines() {
        if line.starts_with("Hidden system packages") {
            break;
        }
        if let Some(rest) = line.strip_prefix("  Package [") {
            current = rest.split(']').next().map(str::to_string);
            if let Some(p) = &current {
                map.insert(p.clone(), Details::default());
            }
            continue;
        }
        let (Some(p), Some((key, value))) = (&current, line.trim().split_once('=')) else { continue };
        let Some(d) = map.get_mut(p) else { continue };
        match key {
            "appId" | "userId" => d.app_id = value.trim().parse().ok(),
            // sharedUser=SharedUserSetting{4a40936 android.uid.se/1068}
            "sharedUser" => {
                d.shared_user = value
                    .split_whitespace()
                    .nth(1)
                    .and_then(|s| s.split('/').next())
                    .map(str::to_string);
            }
            "codePath" => d.code_path = Some(value.trim().to_string()),
            "flags" => {
                d.persistent = value.split_whitespace().any(|f| f == "PERSISTENT");
                d.has_code = value.split_whitespace().any(|f| f == "HAS_CODE");
            }
            _ => {}
        }
    }
    map
}

/// Packages named by the keyboard, accessibility, screensaver and role settings.
pub fn parse_in_use(out: &str) -> HashSet<String> {
    out.split(|c: char| c.is_whitespace() || matches!(c, ':' | ';' | ','))
        .filter_map(|item| item.split('/').next())
        .filter(|p| p.contains('.') && catalog::is_valid_package_name(p))
        .map(str::to_string)
        .collect()
}

fn build_apps(
    every: Vec<String>,
    installed: &HashSet<String>,
    disabled: &HashSet<String>,
    system: &HashSet<String>,
    rss: &HashMap<String, u64>,
    details: &HashMap<String, Details>,
    in_use: &HashSet<String>,
) -> Vec<App> {
    let mut apps: Vec<App> = every
        .into_iter()
        .filter(|p| catalog::is_valid_package_name(p))
        .map(|package| {
            let state = if !installed.contains(&package) {
                AppState::Removed
            } else if disabled.contains(&package) {
                AppState::Disabled
            } else {
                AppState::Installed
            };
            let d = details.get(&package);
            // The factory list, backed up by where the code lives: anything on a read-only
            // partition came with the TV, whatever `pm` said.
            let is_system = system.contains(&package)
                || d.and_then(|d| d.code_path.as_deref()).is_some_and(|path| {
                    ["/system/", "/system_ext/", "/product/", "/vendor/", "/odm/", "/apex/"]
                        .iter()
                        .any(|root| path.starts_with(root))
                });
            let signals = Signals {
                system: is_system,
                persistent: d.is_some_and(|d| d.persistent),
                app_id: d.and_then(|d| d.app_id),
                shared_user: d.and_then(|d| d.shared_user.clone()),
                code_path: d.and_then(|d| d.code_path.clone()),
                // Without details (an old Android), don't guess that it has no code.
                resource_only: d.is_some_and(|d| !d.has_code),
                in_use: in_use.contains(&package),
            };
            let judgement = catalog::judge(&package, &signals);
            App {
                state,
                system: is_system,
                rss_kb: rss.get(&package).copied().unwrap_or(0),
                verdict: judgement.verdict,
                entry: judgement.entry,
                about: judgement.about,
                package,
            }
        })
        .collect();
    // `name()` builds a String, so it's worked out once per app, not once per comparison.
    apps.sort_by_cached_key(|a| (a.verdict, a.name()));
    apps
}

/// `package:com.foo` lines -> names. Ignores warnings mixed into the output.
pub fn parse_package_list(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| l.trim().strip_prefix("package:"))
        .map(|p| p.rsplit_once('=').map_or(p, |(_, name)| name).trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// `ps -A -o RSS,NAME` -> memory per package, adding up `pkg:service` processes.
pub fn parse_ps(out: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    for line in out.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let (Some(rss), Some(name)) = (parts.next(), parts.next()) else { continue };
        let Ok(rss) = rss.parse::<u64>() else { continue };
        let package = name.split(':').next().unwrap_or(name);
        *map.entry(package.to_string()).or_insert(0) += rss;
    }
    map
}

// ---------------------------------------------------------------- privacy

fn privacy_checks(sh: &mut dyn Shell, apps: &[App], checks: &mut Vec<Check>) -> Result<()> {
    // 1. Tracking apps (ACR and friends) still installed. Only factory apps: removing
    // one for the TV's user keeps it on the system partition, so the Restore tab can
    // bring it back. The one-click fix takes only known trackers that are safe to remove
    // (Recommended); the rest are named, to be checked in the Bloatware tab first.
    let present = |a: &&App| a.system && a.state != AppState::Removed && a.removable();
    let trackers: Vec<&App> = apps
        .iter()
        .filter(present)
        .filter(|a| a.kind() == Some(Kind::Tracking) && a.verdict == Verdict::Recommended)
        .collect();
    let to_check: Vec<&App> = apps
        .iter()
        .filter(present)
        .filter(|a| {
            (a.kind() == Some(Kind::Tracking) && a.verdict != Verdict::Recommended)
                || a.verdict == Verdict::Suspected
        })
        .collect();
    let check_first = if to_check.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = to_check.iter().map(|a| a.name()).collect();
        format!(
            " Check these in the Bloatware tab before removing them: {}.",
            names.join(", ")
        )
    };
    checks.push(if trackers.is_empty() && to_check.is_empty() {
        Check {
            section: "Tracking apps",
            title: "No known tracking apps found".into(),
            detail: "Nothing that reports what you watch (ACR) or sends usage data was found.".into(),
            status: Status::Good,
            fixes: vec![],
        }
    } else if trackers.is_empty() {
        Check {
            section: "Tracking apps",
            title: format!("{} app(s) that may track you", to_check.len()),
            detail: format!("Not known for sure.{check_first}"),
            status: Status::Info,
            fixes: vec![],
        }
    } else {
        let names: Vec<String> = trackers.iter().map(|a| format!("{} ({})", a.name(), a.package)).collect();
        let commands = trackers.iter().flat_map(|a| remove_commands(a)).collect();
        Check {
            section: "Tracking apps",
            title: format!("{} tracking app(s) installed", trackers.len()),
            detail: format!(
                "{}. ACR apps report what's on your screen to advertisers.{check_first}",
                names.join(", ")
            ),
            status: Status::Concern,
            fixes: vec![Fix { label: "Remove them".into(), commands, opens_screen: false, confirm: Some(format!(
                "Remove these apps for this TV's user?\n\n{}\n\nYou can bring them back from the Restore tab.",
                names.join("\n")
            )) }],
        }
    });

    // 2-4. Settings that let the TV scan or locate you.
    let out = sh.sh(
        "settings get global wifi_scan_always_enabled; settings get global ble_scan_always_enabled; \
         settings get secure location_mode",
    )?;
    let vals: Vec<&str> = out.lines().map(str::trim).collect();
    let get = |i: usize| vals.get(i).copied().unwrap_or("null");

    checks.push(toggle_check(
        "Scanning",
        "Wi-Fi scanning while Wi-Fi is off",
        "Lets apps and Google find nearby networks to work out where the TV is, even with Wi-Fi off.",
        get(0) == "1",
        "settings put global wifi_scan_always_enabled 0",
        "settings put global wifi_scan_always_enabled 1",
    ));
    checks.push(toggle_check(
        "Scanning",
        "Bluetooth scanning while Bluetooth is off",
        "Lets apps look for nearby Bluetooth devices and beacons even with Bluetooth off.",
        get(1) == "1",
        "settings put global ble_scan_always_enabled 0",
        "settings put global ble_scan_always_enabled 1",
    ));
    let location_on = !matches!(get(2), "0" | "null" | "");
    checks.push(toggle_check(
        "Location",
        "Location",
        "A TV doesn't move. Turning location off stops apps from asking for it. \
         Some weather or local-news apps then ask you for a city instead.",
        location_on,
        "cmd location set-location-enabled false 2>/dev/null; settings put secure location_mode 0",
        "cmd location set-location-enabled true 2>/dev/null; settings put secure location_mode 3",
    ));

    // 5. Accessibility services can read everything on screen.
    let services = sh.sh("settings get secure enabled_accessibility_services")?;
    let services = parse_service_list(&services);
    for svc in &services {
        let ours = svc.starts_with(launcher::PACKAGE);
        let talkback = svc.starts_with("com.google.android.marvin.talkback");
        let mut rest: Vec<&str> = services.iter().map(String::as_str).filter(|s| s != svc).collect();
        rest.dedup();
        let off = set_services_command(&rest);
        checks.push(Check {
            section: "Screen access",
            title: format!("Accessibility service: {svc}"),
            detail: if ours {
                "BlackOut Launcher's Home-button service. It only watches Google TV's home screen.".into()
            } else if talkback {
                "TalkBack screen reader.".into()
            } else {
                "Accessibility services can read everything on screen. Keep it only if you know what it's for.".into()
            },
            status: if ours || talkback { Status::Info } else { Status::Concern },
            fixes: match off {
                Some(cmd) if !ours => vec![Fix::new("Turn off", &[&cmd])],
                _ => vec![],
            },
        });
    }

    // 6. Apps holding the microphone, camera or location.
    let dump = sh.sh(
        "dumpsys package 2>/dev/null | grep -E '^  Package \\[|^Hidden system packages|^    User [0-9]+:|permission\\.(RECORD_AUDIO|CAMERA|ACCESS_FINE_LOCATION|ACCESS_COARSE_LOCATION|ACCESS_BACKGROUND_LOCATION): granted=true'",
    )?;
    for grant in parse_permission_grants(&dump) {
        let app = apps.iter().find(|a| a.package == grant.package);
        // Core system pieces need these to work; listing them is just noise.
        if app.is_none_or(|a| a.verdict == Verdict::Protected) {
            continue;
        }
        let name = app.map_or_else(|| readable_name(&grant.package), App::name);
        let what = permission_label(&grant.permission);
        let fixed = grant.fixed;
        checks.push(Check {
            section: "App permissions",
            title: format!("{name} can use the {what}"),
            detail: if fixed {
                format!("{} - the system gave it this permission and it can't be taken away here.", grant.package)
            } else if grant.by_role {
                format!(
                    "{} - a system role gave it this permission (it's the TV's speech or assistant service), \
                     so Android may give it back.",
                    grant.package
                )
            } else {
                format!("{} - take it away if the app doesn't need it. The app may ask again.", grant.package)
            },
            status: Status::Info,
            fixes: if fixed {
                vec![]
            } else {
                vec![Fix::new("Take away", &[&revoke_command(&grant.package, &grant.permission)])]
            },
        });
    }

    // 7-9. Things only Google's own settings screens can change.
    checks.push(Check {
        section: "Ads & data",
        title: "Advertising ID and ad personalization".into(),
        detail: "Delete your advertising ID so apps can't link what you do into one ad profile. \
                 Only Google's own settings screen can do this."
            .into(),
        status: Status::Info,
        fixes: vec![Fix::open(
            "Open ad settings",
            &["com.google.android.gms.settings.ADS_PRIVACY", "android.settings.PRIVACY_SETTINGS"],
        )],
    });
    if apps.iter().any(|a| a.package == "com.android.adservices.api" && a.state == AppState::Installed) {
        checks.push(Check {
            section: "Ads & data",
            title: "Privacy Sandbox ad topics and measurement".into(),
            detail: "Android's ad topics, app-suggested ads and ad measurement. Turn all three off in its settings."
                .into(),
            status: Status::Info,
            fixes: vec![Fix::open(
                "Open ad privacy",
                &["android.adservices.ui.SETTINGS", "com.google.android.gms.settings.ADS_PRIVACY"],
            )],
        });
    }
    checks.push(Check {
        section: "Ads & data",
        title: "Usage & diagnostics".into(),
        detail: "Turn off sending usage and diagnostics data to Google. If the button finds no screen, it's in \
                 Settings > Privacy > Usage & diagnostics."
            .into(),
        status: Status::Info,
        fixes: vec![Fix::open(
            "Open usage & diagnostics",
            &["com.google.android.gms.usagereporting.GOOGLE_SETTINGS", "android.settings.PRIVACY_SETTINGS"],
        )],
    });
    checks.push(Check {
        section: "Ads & data",
        title: "Ads on Google TV's home screen".into(),
        detail: "Install BlackOut Launcher (Launcher tab), or turn on Settings > Accounts & Sign In > \
                 your account > Apps only mode."
            .into(),
        status: Status::Info,
        fixes: vec![],
    });

    // 10. Network debugging: this app needs it, but it shouldn't stay on.
    checks.push(Check {
        section: "Security",
        title: "Network debugging is on".into(),
        detail: "This app uses it to make changes, but while it's on, any device on your network can ask \
                 to control the TV. Turn it off when you've finished."
            .into(),
        status: Status::Concern,
        fixes: vec![Fix::new("Turn off now", &[DISABLE_DEBUGGING]).confirm(
            "Turn off debugging now?\n\nThis app loses its access straight away. To use it again, turn \
             Network debugging back on in Developer options.",
        )],
    });
    Ok(())
}

/// Turns off USB and Network debugging. adbd stops straight away, so this is the last
/// command the app can send; the worker expects the connection to drop.
pub const DISABLE_DEBUGGING: &str = "settings put global adb_enabled 0";

fn toggle_check(section: &'static str, title: &str, detail: &str, on: bool, off_cmd: &str, on_cmd: &str) -> Check {
    Check {
        section,
        title: format!("{title}: {}", if on { "on" } else { "off" }),
        detail: detail.into(),
        status: if on { Status::Concern } else { Status::Good },
        fixes: vec![if on { Fix::new("Turn off", &[off_cmd]) } else { Fix::new("Turn back on", &[on_cmd]) }],
    }
}

/// The runtime permissions the privacy check looks for.
const PERMISSIONS: &[&str] = &[
    "RECORD_AUDIO",
    "CAMERA",
    "ACCESS_FINE_LOCATION",
    "ACCESS_COARSE_LOCATION",
    "ACCESS_BACKGROUND_LOCATION",
];

fn permission_label(permission: &str) -> &'static str {
    match permission {
        "RECORD_AUDIO" => "microphone",
        "CAMERA" => "camera",
        "ACCESS_BACKGROUND_LOCATION" => "location in the background",
        _ => "location",
    }
}

/// `a/.A:b/.B` -> ["a/.A", "b/.B"]; `null` or empty -> [].
pub fn parse_service_list(out: &str) -> Vec<String> {
    let out = out.trim();
    if out.is_empty() || out == "null" {
        return vec![];
    }
    out.split(':').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// The command that sets the accessibility services to exactly `services`.
/// Returns None if a name could break out of the shell quotes.
pub fn set_services_command(services: &[&str]) -> Option<String> {
    if services.iter().any(|s| !s.chars().all(|c| c.is_ascii_alphanumeric() || "._/$".contains(c))) {
        return None;
    }
    Some(if services.is_empty() {
        "settings delete secure enabled_accessibility_services".into()
    } else {
        format!("settings put secure enabled_accessibility_services '{}'", services.join(":"))
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Grant {
    pub package: String,
    pub permission: String,
    /// Granted by the system or a policy; `pm revoke` would fail.
    pub fixed: bool,
    /// Granted because the app holds a system role (such as the speech service). Android
    /// may hand it back when it re-checks role holders.
    pub by_role: bool,
}

/// Parses the filtered `dumpsys package` output into (package, permission) grants.
/// Runtime permissions are listed per user profile, under each `User N:` line. Only the
/// main user (0) counts, and only for apps it has installed and enabled: a TV can have a
/// second, unused profile (Google TV setup makes one), and an app removed or disabled
/// for user 0 can't use anything.
pub fn parse_permission_grants(out: &str) -> Vec<Grant> {
    // (package, permission) -> (fixed, by_role)
    let mut grants: BTreeMap<(String, String), (bool, bool)> = BTreeMap::new();
    let mut current: Option<String> = None;
    // Whether the lines being read belong to user 0, with the app installed and enabled.
    let mut counts = false;
    for line in out.lines() {
        if line.starts_with("Hidden system packages") {
            break; // the rest repeats factory versions of updated apps
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Package [") {
            current = rest.split(']').next().map(str::to_string);
            counts = false;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("User ")
            && let Some((user, state)) = rest.split_once(':')
        {
            // enabled=2 and 3 are "disabled" and "disabled by the user".
            counts = user == "0"
                && state.contains("installed=true")
                && !state.contains("enabled=2")
                && !state.contains("enabled=3");
            continue;
        }
        if !counts {
            continue;
        }
        let Some(package) = &current else { continue };
        let line = trimmed;
        let Some(perm) = line.strip_prefix("android.permission.") else { continue };
        let Some((perm, rest)) = perm.split_once(':') else { continue };
        // Only the permissions asked for: the name goes into a `pm revoke` command, and an
        // app can declare a permission with any name it likes.
        if !PERMISSIONS.contains(&perm) {
            continue;
        }
        if !rest.contains("granted=true") {
            continue;
        }
        let fixed = rest.contains("SYSTEM_FIXED") || rest.contains("POLICY_FIXED");
        let by_role = rest.contains("GRANTED_BY_ROLE");
        grants
            .entry((package.clone(), perm.to_string()))
            .and_modify(|(f, r)| {
                *f |= fixed;
                *r |= by_role;
            })
            .or_insert((fixed, by_role));
    }
    grants
        .into_iter()
        .map(|((package, permission), (fixed, by_role))| Grant { package, permission, fixed, by_role })
        .collect()
}

/// Takes a runtime permission away and marks that as the user's choice (`user-set`), so
/// Android's default-grant rules don't hand it back; the app can still ask again. Then
/// checks it's really gone: a role or policy can re-grant it at once, and that should
/// be reported rather than look like nothing happened.
pub fn revoke_command(package: &str, permission: &str) -> String {
    let p = format!("android.permission.{permission}");
    format!(
        "pm revoke {package} {p}; pm set-permission-flags {package} {p} user-set >/dev/null 2>&1; \
         if dumpsys package {package} 2>/dev/null | sed '/^Hidden system packages/q' | sed -n '/^ *User 0:/,/^ *User [1-9]/p' \
              | grep -q '{p}: granted=true'; then \
           echo 'Failure: Android gave the permission straight back. A system role or policy grants it.'; fi"
    )
}

/// Opens the first of `actions` that resolves to a real screen. Some TVs map standard
/// actions to a stand-in that only says "no app can open this" (and holds the screen
/// until Back is pressed), so those are skipped.
pub fn open_screen_command(actions: &[&str]) -> String {
    let list = actions.join(" ");
    format!(
        "for a in {list}; do r=$(cmd package resolve-activity --brief -a $a | tail -n 1); \
           case \"$r\" in com.android.tv.frameworkpackagestubs/*|*' '*|'') continue;; esac; \
           am start -a $a >/dev/null 2>&1 && exit 0; \
         done; echo 'Failure: this TV has no settings screen for that.'"
    )
}

/// The first command of a chain, for error messages.
pub fn short_command(command: &str) -> &str {
    command.split([';', '&', '|']).next().unwrap_or(command).trim()
}

// ---------------------------------------------------------------- app actions

/// Commands that remove an app. Factory apps are uninstalled for the TV's user only:
/// the factory copy stays on the read-only system partition (Android can't delete it
/// without root), so a factory reset or the Restore tab brings it back.
pub fn remove_commands(app: &App) -> Vec<String> {
    let mut cmds: Vec<String> = app
        .entry
        .map(|e| e.before_remove.iter().map(|c| c.to_string()).collect())
        .unwrap_or_default();
    cmds.push(if app.system {
        format!("pm uninstall --user 0 {}", app.package)
    } else {
        format!("pm uninstall {}", app.package)
    });
    cmds
}

pub fn disable_commands(app: &App) -> Vec<String> {
    let mut cmds: Vec<String> = app
        .entry
        .map(|e| e.before_remove.iter().map(|c| c.to_string()).collect())
        .unwrap_or_default();
    cmds.push(format!("pm disable-user --user 0 {}", app.package));
    cmds
}

pub fn restore_commands(app: &App) -> Vec<String> {
    match app.state {
        AppState::Removed => vec![
            format!("cmd package install-existing --user 0 {}", app.package),
            format!("pm enable --user 0 {}", app.package),
        ],
        AppState::Disabled => vec![format!("pm enable --user 0 {}", app.package)],
        AppState::Installed => vec![],
    }
}

/// True if a `pm` command's output means it worked.
///
/// Errors are recognised by how a line starts, not by words anywhere in it: success
/// messages repeat the package name, and `com.foo.errorlog` mustn't read as an error.
pub fn pm_succeeded(command: &str, output: &str) -> bool {
    let out = output.to_ascii_lowercase();
    let failed = out.lines().map(str::trim_start).any(|line| {
        ["failure", "error", "exception", "java.", "unknown package", "/system/bin/sh:"]
            .iter()
            .any(|start| line.starts_with(start))
    });
    if failed {
        return false;
    }
    if command.starts_with("pm uninstall") || command.starts_with("cmd package install-existing") {
        return out.contains("success") || out.contains("installed for user");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_list_parsing() {
        let out = "package:com.a\npackage:/system/app/B/B.apk=com.b\r\nWARNING: x\npackage:com.c.d\n";
        assert_eq!(parse_package_list(out), vec!["com.a", "com.b", "com.c.d"]);
    }

    #[test]
    fn ps_adds_up_service_processes() {
        let out = "     RSS NAME\n  71000 com.google.android.katniss:search\n  2000 com.google.android.katniss\n  500 init\n";
        let m = parse_ps(out);
        assert_eq!(m["com.google.android.katniss"], 73000);
        assert_eq!(m["init"], 500);
    }

    #[test]
    fn apps_get_state_and_verdict() {
        let every = vec!["com.realtek.kara".into(), "com.google.android.katniss".into(), "com.android.vending".into()];
        let installed: HashSet<String> = ["com.google.android.katniss", "com.android.vending"].map(String::from).into();
        let disabled: HashSet<String> = ["com.google.android.katniss"].map(String::from).into();
        let system: HashSet<String> = every.iter().cloned().collect();
        let apps = build_apps(every, &installed, &disabled, &system, &HashMap::new(), &HashMap::new(), &HashSet::new());
        let get = |p: &str| apps.iter().find(|a| a.package == p).unwrap();
        assert_eq!(get("com.realtek.kara").state, AppState::Removed);
        assert_eq!(get("com.google.android.katniss").state, AppState::Disabled);
        assert_eq!(get("com.android.vending").verdict, Verdict::Protected);
        assert_eq!(apps[0].verdict, Verdict::Recommended); // sorted by verdict
    }

    #[test]
    fn package_details_from_dumpsys() {
        let out = "  Package [com.android.se] (b16c9c0):\n    appId=1068\n    \
                   sharedUser=SharedUserSetting{4a40936 android.uid.se/1068}\n    \
                   codePath=/system/app/SecureElement\n    \
                   flags=[ SYSTEM HAS_CODE PERSISTENT ALLOW_CLEAR_USER_DATA ALLOW_BACKUP ]\n\
                   \x20 Package [com.realtek.frameworkoverlay] (1):\n    appId=10087\n    \
                   codePath=/product/overlay/RtkFrameworkOverlay.apk\n    flags=[ SYSTEM ALLOW_CLEAR_USER_DATA ]\n\
                   Hidden system packages:\n  Package [com.android.se] (2):\n    appId=1\n";
        let m = parse_package_details(out);
        let se = &m["com.android.se"];
        assert_eq!(se.app_id, Some(1068));
        assert_eq!(se.shared_user.as_deref(), Some("android.uid.se"));
        assert_eq!(se.code_path.as_deref(), Some("/system/app/SecureElement"));
        assert!(se.persistent && se.has_code);
        let overlay = &m["com.realtek.frameworkoverlay"];
        assert!(!overlay.has_code && !overlay.persistent);
        assert_eq!(overlay.shared_user, None);
    }

    #[test]
    fn in_use_packages() {
        let out = "com.google.android.inputmethod.latin/com.android.inputmethod.latin.LatinIME\n\
                   dev.blackhome.launcher/.HomeKeyService:com.example.a11y/.Svc\n\
                   null\ndev.blackhome.launcher/.PictureScreensaver\ndev.blackhome.launcher\n\n";
        let set = parse_in_use(out);
        assert!(set.contains("com.google.android.inputmethod.latin"));
        assert!(set.contains("com.example.a11y"));
        assert!(set.contains("dev.blackhome.launcher"));
        assert!(!set.contains("null"));
    }

    #[test]
    fn permission_grants() {
        const ON: &str = "    User 0: ceDataInode=1 installed=true hidden=false enabled=0 instant=false\n";
        let out = format!(
            "  Package [com.google.android.katniss] (abc):\n{ON}\
             \x20       android.permission.RECORD_AUDIO: granted=true, flags=[ SYSTEM_FIXED|GRANTED_BY_DEFAULT ]\n\
             \x20 Package [org.example.app] (def):\n\
             \x20       android.permission.CAMERA: granted=true, flags=[ ]\n{ON}\
             \x20       android.permission.ACCESS_FINE_LOCATION: granted=true, flags=[ USER_SET ]\n\
             \x20       android.permission.ACCESS_FINE_LOCATION: granted=true, flags=[ USER_SET ]\n\
             Hidden system packages:\n\
             \x20 Package [com.hidden] (x):\n{ON}\
             \x20       android.permission.CAMERA: granted=true\n"
        );
        let out = out.as_str();
        let g = parse_permission_grants(out);
        assert_eq!(g.len(), 2);
        assert_eq!(
            g[0],
            Grant { package: "com.google.android.katniss".into(), permission: "RECORD_AUDIO".into(), fixed: true, by_role: false }
        );
        assert_eq!(g[1].package, "org.example.app");
        assert!(!g[1].fixed);
        let role = "  Package [com.google.android.tts] (a):\n\
                    \x20   User 0: ceDataInode=1 installed=true enabled=0\n\
                    \x20       android.permission.RECORD_AUDIO: granted=true, flags=[ USER_SENSITIVE_WHEN_GRANTED|GRANTED_BY_ROLE]\n";
        assert!(parse_permission_grants(role)[0].by_role);
    }

    /// What the user's TV showed: taken away for user 0, still granted in an unused
    /// second profile (user 10), and apps removed or disabled for user 0.
    #[test]
    fn permission_grants_only_count_user_0() {
        let out = "  Package [com.google.android.tts] (a):\n\
                   \x20   User 0: ceDataInode=0 installed=true hidden=false enabled=0 instant=false\n\
                   \x20       android.permission.RECORD_AUDIO: granted=false, flags=[ USER_SET|GRANTED_BY_ROLE]\n\
                   \x20   User 10: ceDataInode=98724 installed=true hidden=false enabled=0 instant=false\n\
                   \x20       android.permission.RECORD_AUDIO: granted=true, flags=[ GRANTED_BY_ROLE]\n\
                   \x20 Package [com.google.android.katniss] (b):\n\
                   \x20   User 0: ceDataInode=0 installed=false hidden=false enabled=0 instant=false\n\
                   \x20       android.permission.RECORD_AUDIO: granted=true, flags=[ GRANTED_BY_DEFAULT]\n\
                   \x20 Package [com.example.off] (c):\n\
                   \x20   User 0: ceDataInode=0 installed=true hidden=false enabled=3 instant=false\n\
                   \x20       android.permission.CAMERA: granted=true, flags=[ ]\n\
                   \x20 Package [com.example.on] (d):\n\
                   \x20   User 0: ceDataInode=0 installed=true hidden=false enabled=1 instant=false\n\
                   \x20       android.permission.CAMERA: granted=true, flags=[ ]\n\
                   \x20   User 10: ceDataInode=0 installed=true hidden=false enabled=1 instant=false\n\
                   \x20       android.permission.RECORD_AUDIO: granted=true, flags=[ ]\n";
        let g = parse_permission_grants(out);
        assert_eq!(g.len(), 1, "{g:?}");
        assert_eq!((g[0].package.as_str(), g[0].permission.as_str()), ("com.example.on", "CAMERA"));
    }

    #[test]
    fn revoke_and_open_commands() {
        let c = revoke_command("com.google.android.katniss", "RECORD_AUDIO");
        assert!(c.starts_with("pm revoke com.google.android.katniss android.permission.RECORD_AUDIO;"));
        assert!(c.contains("set-permission-flags com.google.android.katniss android.permission.RECORD_AUDIO user-set"));
        assert!(c.contains("grep -q 'android.permission.RECORD_AUDIO: granted=true'"));
        assert!(c.contains("sed -n '/^ *User 0:/,/^ *User [1-9]/p'"));
        assert_eq!(short_command(&c), "pm revoke com.google.android.katniss android.permission.RECORD_AUDIO");
        // The check's message counts as a failure.
        assert!(!pm_succeeded(&c, "Failure: Android gave the permission straight back."));
        assert!(pm_succeeded(&c, ""));

        let o = open_screen_command(&["a.b.C", "d.e.F"]);
        assert!(o.starts_with("for a in a.b.C d.e.F; do"));
        assert!(o.contains("com.android.tv.frameworkpackagestubs/*"));
        assert_eq!(short_command("pm uninstall --user 0 x"), "pm uninstall --user 0 x");
    }

    #[test]
    fn service_list_round_trip() {
        let s = parse_service_list("dev.blackhome.launcher/.HomeKeyService:com.x/com.x.Svc$Inner\n");
        assert_eq!(s.len(), 2);
        let refs: Vec<&str> = s.iter().map(String::as_str).collect();
        assert_eq!(
            set_services_command(&refs).unwrap(),
            "settings put secure enabled_accessibility_services 'dev.blackhome.launcher/.HomeKeyService:com.x/com.x.Svc$Inner'"
        );
        assert!(set_services_command(&["a/'; reboot"]).is_none());
        assert!(parse_service_list("null").is_empty());
    }

    #[test]
    fn pm_result_detection() {
        assert!(pm_succeeded("pm uninstall --user 0 x", "Success"));
        assert!(!pm_succeeded("pm uninstall --user 0 x", "Failure [not installed for 0]"));
        assert!(pm_succeeded("cmd package install-existing --user 0 x", "Package x installed for user: 0"));
        assert!(pm_succeeded("settings put global a 0", ""));
        // The package name is part of the success message.
        assert!(pm_succeeded("cmd package install-existing --user 0 com.x.errorlog", "Package com.x.errorlog installed for user: 0"));
        assert!(pm_succeeded("pm enable --user 0 com.x.failure", "Package com.x.failure new state: enabled"));
        assert!(!pm_succeeded("pm enable --user 0 x", "Exception occurred while executing 'enable':\njava.lang.IllegalArgumentException: Unknown package: x"));
        assert!(!pm_succeeded("am start -a x", "Error: Activity not started, unable to resolve Intent"));
        assert!(!pm_succeeded("x", "/system/bin/sh: x: inaccessible or not found"));
    }

    #[test]
    fn readable_names() {
        assert_eq!(readable_name("com.example.tv.coolplayer"), "Coolplayer");
        assert_eq!(readable_name("org.smarttube.beta"), "Smarttube");
    }
}

/// Prints how every package in a captured scan is judged. Developer tool: capture the
/// outputs `scan_apps` reads into a folder, push it to the device and run
/// `TV_SCAN=/data/local/tmp/tvscan <test binary> --ignored --nocapture judge_captured_scan`.
#[cfg(test)]
#[test]
#[ignore]
fn judge_captured_scan() {
    let dir = std::env::var("TV_SCAN").expect("TV_SCAN folder");
    let read = |f: &str| std::fs::read_to_string(format!("{dir}/{f}")).unwrap_or_default();
    let set = |f: &str| parse_package_list(&read(f)).into_iter().collect::<HashSet<_>>();
    let apps = build_apps(
        parse_package_list(&read("all_u.txt")),
        &set("user0.txt"),
        &set("disabled.txt"),
        &set("system.txt"),
        &parse_ps(&read("ps_rss.txt")),
        &parse_package_details(&read("dumpsys_packages.txt")),
        &parse_in_use(&read("in_use.txt")),
    );
    for a in &apps {
        let known = if a.entry.is_some() { "catalog" } else { "rules" };
        println!("{:<11} {:<8} {:<58} {}", a.verdict.label(), known, a.package, a.about);
    }
}
