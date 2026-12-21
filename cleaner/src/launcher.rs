//! One-click install of BlackOut Launcher, doing what the launcher's README does by hand:
//! install the APK, make it the Home app, and turn on its Home-button service.

use anyhow::{Result, bail};

use crate::scan::{self, Shell};

pub const PACKAGE: &str = "dev.blackhome.launcher";
const HOME_ACTIVITY: &str = "dev.blackhome.launcher/.HomeActivity";
const HOME_SERVICE: &str = "dev.blackhome.launcher/.HomeKeyService";
const SCREENSAVER: &str = "dev.blackhome.launcher/.PictureScreensaver";
/// What Android shows if BlackOut's screensaver is turned off again.
const BASIC_SCREENSAVER: &str = "com.android.dreams.basic/com.android.dreams.basic.Colors";

/// Other launchers' Home-button services. Only one app can catch Home at a time, so
/// these are switched off when BlackOut's is switched on.
const OTHER_HOME_SERVICES: &[&str] = &["com.klevico.monet", "com.spocky.projengmenu"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LauncherStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub home_service_on: bool,
    pub screensaver_on: bool,
    /// Other launchers' services that would be switched off.
    pub competing_services: Vec<String>,
}

impl LauncherStatus {
    pub fn active(&self) -> bool {
        self.installed && self.home_service_on
    }
}

pub fn read_status(sh: &mut dyn Shell) -> Result<LauncherStatus> {
    let out = sh.sh(&format!(
        "pm list packages {PACKAGE}; echo ---; dumpsys package {PACKAGE} | grep -m1 versionName; echo ---; \
         settings get secure enabled_accessibility_services; echo ---; settings get secure screensaver_components"
    ))?;
    let parts: Vec<&str> = out.split("---").collect();
    let part = |i: usize| parts.get(i).copied().unwrap_or("").trim();
    let installed = scan::parse_package_list(part(0)).iter().any(|p| p == PACKAGE);
    let version = part(1)
        .split_once("versionName=")
        .map(|(_, v)| v.trim().to_string())
        .filter(|_| installed);
    let services = scan::parse_service_list(part(2));
    Ok(LauncherStatus {
        installed,
        version,
        home_service_on: services.iter().any(|s| s == HOME_SERVICE),
        screensaver_on: part(3).contains(PACKAGE),
        competing_services: services.into_iter().filter(|s| is_competing(s)).collect(),
    })
}

fn is_competing(service: &str) -> bool {
    let package = service.split('/').next().unwrap_or("");
    package != PACKAGE
        && (OTHER_HOME_SERVICES.contains(&package) || package.to_ascii_lowercase().contains("launcher"))
}

/// Installs the bundled APK and switches the TV over to it. Returns a log of the steps.
pub fn install(sh: &mut dyn Shell, apk: &[u8]) -> Result<Vec<String>> {
    let mut log = Vec::new();
    let out = sh.install_apk(apk)?;
    if !out.contains("Success") {
        if out.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
            bail!(
                "A BlackOut Launcher signed with a different key is already installed. \
                 Remove it first (button below), then install again."
            );
        }
        bail!("Install failed: {out}");
    }
    log.push("Installed BlackOut Launcher".to_string());

    // `set-home-activity` prints "Success" or "Error: ...". Where it fails, Android 10+
    // can still be told through its Home role, which prints nothing when it works.
    let home = sh.sh(&format!(
        "out=$(cmd package set-home-activity {HOME_ACTIVITY} 2>&1); echo \"$out\"; \
         case \"$out\" in *Success*) ;; *) cmd role add-role-holder --user 0 android.app.role.HOME {PACKAGE} 0 2>&1 \
           && echo 'Success (Home role)';; esac"
    ))?;
    if home.contains("Success") {
        log.push("Set it as the Home app".to_string());
    } else {
        log::warn!("setting the Home app failed: {}", home.trim());
        log.push("Couldn't make it the default Home app; its Home-button service still opens it".to_string());
    }

    let current = scan::parse_service_list(&sh.sh("settings get secure enabled_accessibility_services")?);
    let mut keep: Vec<&str> = current
        .iter()
        .map(String::as_str)
        .filter(|s| !is_competing(s) && *s != HOME_SERVICE)
        .collect();
    let dropped: Vec<&String> = current.iter().filter(|s| is_competing(s)).collect();
    keep.push(HOME_SERVICE);
    let Some(cmd) = scan::set_services_command(&keep) else {
        bail!("an accessibility service has an unexpected name; not changing them");
    };
    sh.sh(&cmd)?;
    sh.sh("settings put secure accessibility_enabled 1")?;
    log.push("Turned on the Home-button service".to_string());
    for d in dropped {
        log.push(format!("Turned off another launcher's Home service: {d}"));
    }
    Ok(log)
}

pub fn set_screensaver(sh: &mut dyn Shell, on: bool) -> Result<()> {
    let component = if on { SCREENSAVER } else { BASIC_SCREENSAVER };
    sh.sh(&format!("settings put secure screensaver_components {component}"))?;
    Ok(())
}

pub fn open(sh: &mut dyn Shell) -> Result<()> {
    sh.sh(&format!("am start -n {HOME_ACTIVITY}"))?;
    Ok(())
}

/// Removes BlackOut Launcher. Google TV's own home screen comes back straight away.
pub fn remove(sh: &mut dyn Shell) -> Result<()> {
    let current = scan::parse_service_list(&sh.sh("settings get secure enabled_accessibility_services")?);
    let keep: Vec<&str> = current.iter().map(String::as_str).filter(|s| !s.starts_with(PACKAGE)).collect();
    if let Some(cmd) = scan::set_services_command(&keep) {
        sh.sh(&cmd)?;
    }
    let saver = sh.sh("settings get secure screensaver_components")?;
    if saver.contains(PACKAGE) {
        set_screensaver(sh, false)?;
    }
    let out = sh.sh(&format!("pm uninstall {PACKAGE}"))?;
    if !out.contains("Success") {
        bail!("Uninstall failed: {}", out.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn competing_services() {
        assert!(is_competing("com.klevico.monet/.HomeService"));
        assert!(is_competing("org.example.mylauncher/.Svc"));
        assert!(!is_competing(HOME_SERVICE));
        assert!(!is_competing("com.google.android.marvin.talkback/.TalkBackService"));
    }
}
