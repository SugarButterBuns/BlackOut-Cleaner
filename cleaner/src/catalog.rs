//! What we know about pre-installed packages: what each one does, which are bloat, and
//! which must never be touched.
//!
//! A package is judged in this order:
//! 1. The catalog below, written from a full scan of a Realtek Google TV plus the rules in
//!    DEBLOAT.md. Every entry says what the package does.
//! 2. What the TV itself reports about the package (see [`Signals`]): Android keeps it
//!    running, it lives in a locked system module, it's a resource overlay, it runs with
//!    the system's own user ID, or it's in use as the keyboard or a default app. Any of
//!    these makes it Protected.
//! 3. Name rules: Android, Google, chipset-maker and TV-maker prefixes, and words such as
//!    `update` or `factory`, are Protected; words that hint at ads or tracking make it
//!    Suspected.
//! 4. Anything left is Unknown.

/// How safe it is to remove a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// Known bloat or tracking; nothing you'd miss.
    Recommended,
    /// Known, but removing it takes away a feature some people use.
    Optional,
    /// Unknown, but its name suggests ads, tracking or demo content. Check before removing.
    Suspected,
    /// Unknown package. Only for people who know what it is.
    Unknown,
    /// Needed for the TV to work. The app never offers to remove it.
    Protected,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Recommended => "Recommended",
            Verdict::Optional => "Optional",
            Verdict::Suspected => "Suspected",
            Verdict::Unknown => "Unknown",
            Verdict::Protected => "Protected",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tracking,
    Demo,
    Vendor,
    Google,
    Streaming,
    /// Part of Android itself.
    System,
    /// Part of Google TV.
    GoogleTv,
    /// The chipset maker's or TV maker's hardware services.
    Hardware,
    /// BlackOut's own apps.
    BlackOut,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Tracking => "Tracking",
            Kind::Demo => "Store demo",
            Kind::Vendor => "TV maker extra",
            Kind::Google => "Google extra",
            Kind::Streaming => "Streaming app",
            Kind::System => "Android system",
            Kind::GoogleTv => "Google TV system",
            Kind::Hardware => "TV hardware",
            Kind::BlackOut => "BlackOut",
        }
    }
}

#[derive(Debug)]
pub struct Entry {
    pub package: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    pub verdict: Verdict,
    /// What it does, or what you lose without it.
    pub note: &'static str,
    /// Shell commands to run before removing it (each one on its own).
    pub before_remove: &'static [&'static str],
}

const fn e(
    package: &'static str,
    name: &'static str,
    kind: Kind,
    verdict: Verdict,
    note: &'static str,
) -> Entry {
    Entry { package, name, kind, verdict, note, before_remove: &[] }
}

/// A package that must stay, with what it does.
const fn keep(package: &'static str, name: &'static str, kind: Kind, note: &'static str) -> Entry {
    e(package, name, kind, Verdict::Protected, note)
}

/// Google's ambient screensaver. If it's the screensaver in use, switching to the basic
/// one first keeps the TV from trying to start a screensaver that's gone. Any other
/// screensaver (such as BlackOut's) is left alone.
const DREAMX_FIRST: &[&str] = &[
    "case \"$(settings get secure screensaver_components)\" in *dreamx*) \
     settings put secure screensaver_components com.android.dreams.basic/com.android.dreams.basic.Colors;; esac",
];

use Kind::*;
use Verdict::{Optional as Opt, Recommended as Rec};

pub static CATALOG: &[Entry] = &[
    // ------------------------------------------------------------ bloat: tracking
    e("tv.anoki.acr.anokiacroptin", "Anoki ACR", Tracking, Rec,
      "Automatic content recognition: reports what's on screen for ad targeting."),
    e("com.google.android.feedback", "Google Feedback", Tracking, Rec,
      "Sends feedback and crash reports to Google."),
    e("com.google.android.partnersetup", "Google partner setup", Tracking, Opt,
      "Reports which TV maker and promotion the TV came from (RLZ codes) and hands partner IDs to \
       Google apps. Disable it first and check that Google apps still work before removing it."),
    // ------------------------------------------------------------ bloat: store demo
    e("com.realtek.retailmode", "Retail mode", Demo, Rec, "Store demo mode. Never used at home."),
    // ------------------------------------------------------------ bloat: TV maker extras
    e("com.realtek.kara", "Karaoke", Vendor, Rec, "Karaoke app."),
    e("com.realtek.karaoke.userguide", "Karaoke guide", Vendor, Rec, "User guide for the karaoke app."),
    e("com.seraphic.hbbtv.app", "HbbTV", Vendor, Opt,
      "\"Red button\" extras on antenna channels. You lose them."),
    e("com.seraphic.webview", "HbbTV web engine", Vendor, Opt,
      "The web engine the HbbTV red-button app runs in. It isn't the WebView other apps use \
       (that's Android System WebView), so only HbbTV needs it."),
    e("com.rtk.mediabrowser", "Media browser", Vendor, Opt,
      "Plays media from a USB drive. You lose USB playback."),
    e("com.realtek.leanbacklauncher.partnercustomizer", "Home screen customizer", Vendor, Opt,
      "Gives Google TV's home screen the TV maker's app order and settings, and stays running \
       (about 55 MB). BlackOut Launcher doesn't use it. Disable rather than remove, and turn it \
       back on if you go back to Google TV's home screen."),
    e("com.sony.dtv.sonyselect", "Sony Select", Vendor, Opt, "Sony's app recommendations."),
    // ------------------------------------------------------------ bloat: Google extras
    e("com.google.android.play.games", "Google Play Games", Google, Rec,
      "Games hub. Games keep working without it."),
    e("com.google.android.marvin.talkback", "TalkBack", Google, Opt,
      "Screen reader. Keep it if anyone in your home uses it."),
    e("com.google.android.katniss", "Voice search & Assistant", Google, Opt,
      "The mic button. Frees about 70 MB of memory, the biggest single saving."),
    e("com.google.android.videos", "Google TV Shop", Google, Opt,
      "The Shop tab and your purchased movies."),
    Entry {
        package: "com.google.android.apps.tv.dreamx",
        name: "Google ambient screensaver",
        kind: Google,
        verdict: Opt,
        note: "Google's screensaver (about 24 MB). The basic screensaver is switched on first.",
        before_remove: DREAMX_FIRST,
    },
    e("com.google.android.syncadapters.calendar", "Calendar sync", Google, Opt,
      "Syncs a Google calendar that no TV app shows."),
    e("com.google.android.tts", "Speech engine", Google, Opt, "Text-to-speech. TalkBack needs it."),
    // ------------------------------------------------------------ bloat: streaming apps
    e("com.google.android.youtube.tvkids", "YouTube Kids", Streaming, Opt, "Remove if no one uses it."),
    e("com.netflix.tokenmanager", "Netflix helper", Streaming, Opt,
      "Netflix sign-in helper. Only remove it if you don't use Netflix."),
    e("com.netflix.ninja", "Netflix", Streaming, Opt, "Remove if you don't use it."),
    e("com.google.android.youtube.tv", "YouTube", Streaming, Opt,
      "Remove if you use another YouTube app, such as SmartTube."),
    e("com.google.android.youtube.tvmusic", "YouTube Music", Streaming, Opt, "Remove if you don't use it."),
    e("com.amazon.amazonvideo.livingroom", "Prime Video", Streaming, Opt, "Remove if you don't use it."),
    e("com.disney.disneyplus", "Disney+", Streaming, Opt, "Remove if you don't use it."),
    e("com.spotify.tv.android", "Spotify", Streaming, Opt, "Remove if you don't use it."),
    e("com.hulu.livingroomplus", "Hulu", Streaming, Opt, "Remove if you don't use it."),
    e("com.wbd.stream", "Max", Streaming, Opt, "Remove if you don't use it."),
    e("com.apple.atve.androidtv.appletv", "Apple TV", Streaming, Opt, "Remove if you don't use it."),
    e("com.plexapp.android", "Plex", Streaming, Opt, "Remove if you don't use it."),
    e("com.cbs.ott", "Paramount+", Streaming, Opt, "Remove if you don't use it."),
    e("com.peacocktv.peacockandroid", "Peacock", Streaming, Opt, "Remove if you don't use it."),
    e("tv.pluto.android", "Pluto TV", Streaming, Opt, "Free channels with ads. Remove if you don't use it."),
    // ------------------------------------------------------------ Android system
    keep("android", "Android framework", System, "Android itself: the core every app runs on."),
    keep("com.android.adservices.api", "Ad services (Privacy Sandbox)", System,
         "Google's on-device ad-interest system. It's a locked system module; turn ad tracking off \
          in the Privacy tab instead."),
    keep("com.android.sdksandbox", "SDK sandbox", System,
         "Runs advertising code apart from the apps that use it (Privacy Sandbox). Locked system module."),
    keep("com.android.ondevicepersonalization.services", "On-device personalization", System,
         "Privacy Sandbox piece that picks ads on the TV instead of on a server. Locked system module."),
    keep("com.android.federatedcompute.services", "Federated compute", System,
         "Trains Google's machine-learning models on the device. Locked system module."),
    keep("com.android.backupconfirm", "Backup confirmation", System,
         "Asks before a full backup or restore over USB."),
    keep("com.android.bluetooth", "Bluetooth", System,
         "Bluetooth, which the remote uses on most Google TVs."),
    keep("com.android.cameraextensions", "Camera extensions", System,
         "Camera effects for camera apps. Doesn't run on a TV without a camera."),
    keep("com.android.captiveportallogin", "Wi-Fi sign-in", System,
         "Opens hotel and café Wi-Fi sign-in pages."),
    keep("com.android.certinstaller", "Certificate installer", System,
         "Installs security certificates for Wi-Fi and VPNs."),
    keep("com.android.companiondevicemanager", "Companion devices", System,
         "Pairs the TV with phones and accessories."),
    keep("com.android.connectivity.resources", "Connectivity settings", System,
         "Settings for Android's network connection service."),
    keep("com.android.cts.ctsshim", "Test placeholder", System,
         "Empty placeholder Android uses to check system-module updates."),
    keep("com.android.cts.priv.ctsshim", "Test placeholder", System,
         "Empty placeholder Android uses to check system-module updates."),
    keep("com.android.devicelockcontroller", "Device lock", System,
         "Locks financed phones if payments stop. Does nothing on a TV you own. Locked system module."),
    keep("com.android.dreams.basic", "Basic screensaver", System,
         "The plain screensaver the TV falls back to."),
    keep("com.android.dynsystem", "Dynamic system updates", System,
         "Lets developers boot test system images. Idle otherwise."),
    keep("com.android.externalstorage", "USB storage access", System, "Lets apps read USB drives."),
    keep("com.android.health.connect.backuprestore", "Health Connect backup", System,
         "Backs up fitness data. Unused on a TV. Locked system module."),
    keep("com.android.healthconnect.controller", "Health Connect", System,
         "Fitness data store from phones. Unused on a TV. Locked system module."),
    keep("com.android.hotspot2.osulogin", "Passpoint sign-up", System,
         "Signs up to Passpoint (Hotspot 2.0) Wi-Fi networks."),
    keep("com.android.htmlviewer", "HTML viewer", System, "Shows legal notices and licences."),
    keep("com.android.inputdevices", "Input devices", System,
         "Keyboard layouts for USB and Bluetooth keyboards."),
    keep("com.android.intentresolver", "App chooser", System, "The \"Open with\" chooser."),
    keep("com.android.keychain", "Key chain", System, "Stores security certificates and keys."),
    keep("com.android.localtransport", "Local backup", System, "Backs up app data on the TV itself."),
    keep("com.android.location.fused", "Location provider", System,
         "Works out location from Wi-Fi and the network. Turn location off in the Privacy tab instead."),
    keep("com.android.managedprovisioning", "Work setup", System,
         "Sets up devices managed by a company. Idle otherwise."),
    keep("com.android.nearby.halfsheet", "Nearby pop-ups", System,
         "Pop-ups for pairing Fast Pair accessories."),
    keep("com.android.networkstack", "Network stack", System,
         "Connects to Wi-Fi and Ethernet, gets an address and checks the internet works."),
    keep("com.android.networkstack.tethering", "Tethering", System,
         "Shares the TV's connection; part of the network system."),
    keep("com.android.pacprocessor", "Proxy scripts", System, "Reads proxy auto-config scripts."),
    keep("com.android.providers.calendar", "Calendar storage", System, "Stores calendar data for apps."),
    keep("com.android.providers.contacts", "Contacts storage", System,
         "Stores contacts. System pieces expect it to exist."),
    keep("com.android.providers.downloads", "Download manager", System,
         "Downloads files for apps and the Play Store."),
    keep("com.android.providers.media", "Media storage", System, "Indexes photos, music and videos."),
    keep("com.android.providers.media.module", "Media storage", System,
         "Indexes photos, music and videos, and controls which apps see them."),
    keep("com.android.providers.settings", "Settings storage", System,
         "Stores every system setting. The TV can't start without it."),
    keep("com.android.providers.tv", "TV channels", System,
         "Stores channel lists and the programme guide for antenna, cable and app channels."),
    keep("com.android.providers.userdictionary", "User dictionary", System,
         "Words you've added to the keyboard."),
    keep("com.android.proxyhandler", "Proxy handler", System, "Applies proxy settings."),
    keep("com.android.rkpdapp", "Key provisioning", System,
         "Gets hardware-backed security keys, which DRM video and app checks need. Locked system module."),
    keep("com.android.se", "Secure element", System,
         "Talks to the secure hardware chip. Android keeps it running."),
    keep("com.android.settings", "Settings", System, "The Settings app."),
    keep("com.android.settings.intelligence", "Settings search", System,
         "Search and suggestions in Settings."),
    keep("com.android.sharedstoragebackup", "Shared storage backup", System,
         "Includes shared files in full backups."),
    keep("com.android.shell", "Shell", System,
         "Runs ADB commands, including BlackOut Cleaner's. Without it this app is locked out."),
    keep("com.android.statementservice", "App links", System,
         "Checks which app should open which web links."),
    keep("com.android.systemui", "System UI", System,
         "Notifications, the volume bar and system dialogs."),
    keep("com.android.tv", "Live TV", System,
         "Live TV: antenna and cable channels and the TV inputs (on some TVs, an empty stand-in)."),
    keep("com.android.tv.feedbackconsent", "Feedback consent", System,
         "Asks whether to include diagnostics when you send feedback. Does nothing on its own."),
    keep("com.android.tv.frameworkpackagestubs", "Missing-app stand-ins", System,
         "Shows a message when something tries to open an app a TV doesn't have, such as a web browser."),
    keep("com.android.tv.mdnsoffloadmanager", "Cast discovery (standby)", System,
         "Keeps the TV findable for casting while it sleeps."),
    keep("com.android.tv.settings", "Settings", System, "The TV's Settings app."),
    keep("com.android.uwb.resources", "Ultra-wideband settings", System,
         "Settings for ultra-wideband radios, which TVs don't have."),
    keep("com.android.vending", "Google Play Store", GoogleTv,
         "Installs and updates apps, including Google's own system parts."),
    keep("com.android.virtualmachine.res", "Virtual machines", System,
         "Resources for Android's virtual-machine feature."),
    keep("com.android.vpndialogs", "VPN prompts", System, "Confirms VPN connections."),
    keep("com.android.wallpaperbackup", "Wallpaper backup", System, "Includes the wallpaper in backups."),
    keep("com.android.wifi.dialog", "Wi-Fi prompts", System, "Wi-Fi pop-ups and prompts."),
    keep("com.android.wifi.resources", "Wi-Fi settings", System, "Settings for Android's Wi-Fi service."),
    keep("com.google.android.packageinstaller", "Package installer", System,
         "Installs, updates and uninstalls apps."),
    keep("com.google.android.permissioncontroller", "Permission controller", System,
         "Shows permission prompts and manages what each app may do."),
    keep("com.google.android.safetycenter.resources", "Safety Center", System,
         "Text and icons for the security and privacy pages."),
    keep("com.google.android.ext.services", "Android services library", System,
         "Notification ranking, autofill helpers and other system services. Locked system module."),
    keep("com.google.android.ext.shared", "Shared system library", System,
         "Code some system apps share."),
    keep("com.google.android.modulemetadata", "Module list", System,
         "Lists Android's system modules for Google Play system updates."),
    keep("com.google.android.webview", "Android System WebView", System,
         "Shows web pages inside apps, such as sign-in and help screens."),
    keep("com.google.android.configupdater", "Config updater", System,
         "Updates security data such as trusted certificate lists."),
    keep("com.google.mainline.telemetry", "Module telemetry", System,
         "Placeholder for Google's system-module telemetry. Android won't remove it."),
    keep("com.google.mainline.adservices", "Module ad services", System,
         "Placeholder for the ad services system module. Android won't remove it."),
    // ------------------------------------------------------------ Google TV
    keep("com.google.android.gms", "Google Play services", GoogleTv,
         "Sign-in, casting, updates and most Google features. The TV breaks without it."),
    keep("com.google.android.gsf", "Google Services Framework", GoogleTv,
         "Google account and push-message plumbing for Play services."),
    keep("com.google.android.apps.tv.launcherx", "Google TV home", GoogleTv,
         "Google TV's home screen. It also hosts parts of setup and settings, so removing it can \
          break the TV even with BlackOut as your home screen."),
    keep("com.google.android.tungsten.setupwraith", "Google TV setup", GoogleTv,
         "First-time setup. Removing it can wipe saved Wi-Fi and break setup after a reset."),
    keep("com.google.android.apps.mediashell", "Chromecast built-in", GoogleTv,
         "Lets phones and computers cast to the TV."),
    keep("com.google.android.tv.remote.service", "Remote service", GoogleTv,
         "Handles the remote, and the Google TV remote on your phone."),
    keep("com.google.android.tv.googletvremotepairer", "Remote pairing", GoogleTv,
         "Pairs Bluetooth remotes."),
    keep("com.google.android.tv.googletvremotepairer.customizationsample", "Remote pairing setup", GoogleTv,
         "The TV maker's settings for remote pairing."),
    keep("com.google.android.tv.dfuservice", "Remote firmware updates", GoogleTv,
         "Updates the remote's firmware."),
    keep("com.google.android.tv.globalkeyhandler", "Remote buttons", GoogleTv,
         "Makes buttons such as Input and Settings work in every app."),
    keep("com.google.android.tv.inputplayer", "TV input player", GoogleTv,
         "Shows HDMI and antenna inputs full-screen."),
    keep("com.google.android.inputmethod.latin", "Gboard", GoogleTv,
         "The on-screen keyboard; usually the only one."),
    keep("com.google.android.tvlauncher", "Android TV home", GoogleTv, "The older Android TV home screen."),
    keep("com.google.android.leanbacklauncher", "Android TV home", GoogleTv, "The older Android TV home screen."),
    // ------------------------------------------------------------ TV hardware (Realtek sets)
    keep("com.realtek.systemservice", "Realtek system service", Hardware,
         "The core TV hardware service: picture, sound and HDMI. Android keeps it running."),
    keep("com.realtek.power", "Power service", Hardware, "Standby, wake-up and power-on behaviour."),
    keep("com.realtek.hw.configprovider", "Hardware config", Hardware,
         "Tells the system which panel, tuner and ports this TV has."),
    keep("com.realtek.display.monitor", "Display monitor", Hardware, "Watches the panel and the HDMI signal."),
    keep("com.realtek.energymode", "Energy modes", Hardware, "The power-saving modes in Settings."),
    keep("com.realtek.menu", "Picture & sound menu", Hardware,
         "The quick menu for picture, sound, Dolby Atmos and power settings."),
    keep("com.realtek.slices", "Settings pages", Hardware,
         "Supplies the TV's picture and sound pages to Settings."),
    keep("com.realtek.connecteddevices", "Connected devices", Hardware,
         "The Bluetooth and HDMI-CEC devices page in Settings."),
    keep("com.realtek.globalkeyhandler", "TV remote buttons", Hardware,
         "Handles the TV maker's own remote buttons."),
    keep("com.realtek.rtkvirtualkeyboard", "Virtual keyboard", Hardware, "Realtek's input helper for keyboards."),
    keep("com.realtek.secservice", "Security service", Hardware,
         "Realtek's link to the secure hardware, used for protected (DRM) video."),
    keep("com.realtek.setupwizard", "TV setup", Hardware,
         "The TV maker's part of first-time setup: country, tuner and picture mode."),
    keep("com.realtek.statusbar", "Status bar", Hardware, "The TV's status bar and pop-ups."),
    keep("com.realtek.media.notification", "Format notices", Hardware,
         "Shows which audio or video format is playing."),
    keep("com.realtek.mdnsoffload", "Cast discovery (standby)", Hardware,
         "Keeps the TV findable for casting while it sleeps."),
    keep("com.realtek.tv", "Live TV", Hardware, "Antenna and cable channels, and the TV inputs."),
    keep("com.realtek.tv.atsc", "ATSC tuner", Hardware, "Digital antenna channels (North America, Korea)."),
    keep("com.realtek.tv.atv", "Analogue tuner", Hardware, "Analogue antenna channels."),
    keep("com.realtek.tv.isdb", "ISDB tuner", Hardware, "Digital antenna channels (Japan, South America)."),
    keep("com.realtek.dtv", "DVB tuner", Hardware, "Digital antenna and cable channels (DVB: Europe and elsewhere)."),
    keep("com.realtek.dtmb", "DTMB tuner", Hardware, "Digital antenna channels (China)."),
    keep("com.realtek.android.tv.inputplayer.customization", "Input player settings", Hardware,
         "The TV maker's settings for the full-screen HDMI and antenna player."),
    keep("com.realtek.tv.passthrough", "HDMI & AV inputs", Hardware, "The HDMI and AV inputs."),
    keep("com.realtek.tv110factorytools", "Factory tools", Hardware, "Service tools used at the factory and by repairers."),
    keep("com.realsil.ota", "Remote updates", Hardware, "Updates the remote's firmware."),
    keep("com.expressluck.tvfactory", "Factory & hotel menu", Hardware,
         "The TV maker's factory menu and hotel mode, including the network address (MAC) tools. \
          Removing factory tools can break servicing."),
    // ------------------------------------------------------------ BlackOut
    keep("dev.blackhome.launcher", "BlackOut Launcher", BlackOut, "Managed in the Launcher tab."),
    keep("dev.blackhome.cleaner", "BlackOut Cleaner", BlackOut, "This app."),
];

/// Name prefixes of packages that must never be removed, with what they are.
///
/// Every Android and Google system package (`android.*`, `com.android.*`,
/// `com.google.android.*`) is protected unless the catalog above knows it's bloat. Some of
/// them are overlays or framework pieces the TV can't boot without, and their names
/// don't say which.
static PROTECTED_PREFIXES: &[(&str, &str)] = &[
    ("android.", "Part of Android itself."),
    ("com.android.", "Part of Android itself."),
    ("com.google.android.trichromelibrary", "The shared Chrome library Android System WebView runs on."),
    ("com.google.android.", "Part of Google TV or Android."),
    ("com.google.mainline.", "Placeholder for an Android system module. Android won't remove it."),
    // Chipset makers' system services (tuner, picture, power).
    ("com.realtek.", "A Realtek chipset service (picture, sound, tuner or power)."),
    ("com.realsil.", "A Realtek chipset service."),
    ("com.mediatek.", "A MediaTek chipset service (picture, sound, tuner or power)."),
    ("com.mstar.", "A MStar chipset service (picture, sound, tuner or power)."),
    ("com.amlogic.", "An Amlogic chipset service (picture, sound, tuner or power)."),
    ("com.droidlogic.", "An Amlogic chipset service (picture, sound, tuner or power)."),
    ("com.novatek.", "A Novatek chipset service (picture, sound, tuner or power)."),
    // TV makers' own system services.
    ("com.sony.dtv.", "A Sony TV system service."),
    ("com.tcl.", "A TCL TV system service."),
    ("com.tpvision.", "A Philips (TP Vision) TV system service."),
    ("org.droidtv.", "A Philips (TP Vision) TV system service."),
    ("com.hisense.", "A Hisense TV system service."),
    ("com.mitv.", "A Xiaomi TV system service."),
    ("com.xiaomi.mitv.", "A Xiaomi TV system service."),
    ("com.skyworth.", "A Skyworth TV system service."),
    ("com.sharp.", "A Sharp TV system service."),
];

static PROTECTED_FRAGMENTS: &[&str] = &[
    "overlay", "resources", "factory", ".ota", "update", "setupwizard", "launcher", "inputmethod",
    "keyboard", "permission", "framework", "provision", "systemservice",
];

/// Name fragments that suggest tracking, ads or demo content.
static SUSPICIOUS_FRAGMENTS: &[&str] = &[
    ".acr", "acr.", "samba", "alphonso", "inscape", "gracenote", "analytics", "telemetry", "tracking",
    "advert", ".ads.", "adservice", "retailmode", "retaildemo", "storemode", "shopdemo", "feedback",
];

/// What the TV reports about a package, from `dumpsys package` and its settings.
#[derive(Debug, Clone, Default)]
pub struct Signals {
    /// Came with the TV, as opposed to installed by the user.
    pub system: bool,
    /// Android keeps it running at all times (`PERSISTENT`).
    pub persistent: bool,
    /// The Linux user ID it runs as; below 10000 means a core system ID such as `system`.
    pub app_id: Option<u32>,
    /// The user ID it shares with other packages, such as `android.uid.system`.
    pub shared_user: Option<String>,
    /// Where its APK lives, such as `/system/app/Foo` or `/apex/...`.
    pub code_path: Option<String>,
    /// Holds no code (`HAS_CODE` missing): a resource overlay or similar.
    pub resource_only: bool,
    /// In use right now as the keyboard, an accessibility service, the screensaver or a
    /// default app.
    pub in_use: bool,
}

/// The verdict on a package and a sentence on what it is.
#[derive(Debug, Clone, Copy)]
pub struct Judgement {
    pub verdict: Verdict,
    pub about: &'static str,
    /// The catalog entry the verdict came from, if the package is in it.
    pub entry: Option<&'static Entry>,
}

pub fn lookup(package: &str) -> Option<&'static Entry> {
    CATALOG.iter().find(|e| e.package == package)
}

/// Classifies a pre-installed package by name alone (no information from the TV).
pub fn verdict(package: &str) -> Verdict {
    judge(package, &Signals { system: true, ..Signals::default() }).verdict
}

/// Classifies any package. Catalog entries win, so `com.realtek.kara` is bloat even though
/// it runs as `system` and other `com.realtek.*` packages are protected.
pub fn judge(package: &str, s: &Signals) -> Judgement {
    let j = |verdict, about| Judgement { verdict, about, entry: None };
    if let Some(entry) = lookup(package) {
        return Judgement { verdict: entry.verdict, about: entry.note, entry: Some(entry) };
    }
    if let Some(reason) = protected_reason(package, s) {
        return j(Verdict::Protected, reason);
    }
    let about = if s.system {
        "Came with the TV. BlackOut Cleaner doesn't know what it does."
    } else {
        "You installed this app."
    };
    // Only for apps that came with the TV: an app you installed yourself whose name just
    // happens to contain "tracking" (a parcel tracker, say) is your choice, not bloat.
    if s.system && SUSPICIOUS_FRAGMENTS.iter().any(|f| package.contains(f)) {
        return j(Verdict::Suspected, about);
    }
    j(Verdict::Unknown, about)
}

/// Why a package must stay, or `None` if nothing says so.
fn protected_reason(package: &str, s: &Signals) -> Option<&'static str> {
    if s.in_use {
        return Some("In use right now as your keyboard, screensaver, an accessibility service or a default app.");
    }
    // Apps you installed yourself can always go (bar the ones in use).
    if !s.system {
        return None;
    }
    let path = s.code_path.as_deref().unwrap_or("");
    if s.persistent {
        return Some("A core service Android keeps running at all times.");
    }
    if path.starts_with("/apex/") {
        return Some("Part of a locked Android system module, updated through Google Play system updates.");
    }
    if s.resource_only || path.contains("/overlay/") || package.contains("overlay") {
        return Some(
            "A resource overlay: it changes the text, look or settings of another system app. \
             It has no code of its own and uses no memory.",
        );
    }
    if s.app_id.is_some_and(|id| id < 10_000) {
        return Some("Runs with system-level rights (a core system user ID). Removing it can break basic features.");
    }
    if s.shared_user.as_deref().is_some_and(|u| u.starts_with("android.") || u.starts_with("com.google.uid")) {
        return Some("Shares its user ID with core system apps, so it's part of them.");
    }
    if let Some((_, why)) = PROTECTED_PREFIXES.iter().find(|(p, _)| package.starts_with(p)) {
        return Some(why);
    }
    if PROTECTED_FRAGMENTS.iter().any(|f| package.contains(f)) {
        return Some("Its name marks it as a system part (updates, setup, keyboard, factory or framework).");
    }
    None
}

/// Package names are passed to shell commands, so only plain names are accepted.
pub fn is_valid_package_name(package: &str) -> bool {
    !package.is_empty()
        && package.len() <= 255
        && package
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
        && !package.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_bloat_beats_vendor_protection() {
        assert_eq!(verdict("com.realtek.kara"), Verdict::Recommended);
        assert_eq!(verdict("com.realtek.tv"), Verdict::Protected);
        // Kara runs as `system`, but the catalog knows it's bloat.
        let system_uid = Signals { system: true, app_id: Some(1000), ..Signals::default() };
        assert_eq!(judge("com.realtek.kara", &system_uid).verdict, Verdict::Recommended);
    }

    #[test]
    fn critical_packages_are_protected() {
        for p in [
            "com.google.android.apps.tv.launcherx",
            "com.google.android.tungsten.setupwraith",
            "com.android.vending",
            "com.google.android.gms",
            "com.google.android.apps.mediashell",
            "com.google.android.tv.remote.service",
            "com.realsil.ota",
            "com.expressluck.tvfactory",
            "com.android.providers.settings",
            "com.android.systemui.accessibility.accessibilitymenu",
            "android.auto_generated_rro_vendor__",
            "com.google.android.configupdater",
            "com.google.mainline.telemetry",
            "com.google.mainline.adservices",
            "com.google.android.trichromelibrary_755910930",
            "com.tcl.tvinput",
            "org.droidtv.settings",
            "dev.blackhome.cleaner",
        ] {
            assert_eq!(verdict(p), Verdict::Protected, "{p}");
        }
    }

    #[test]
    fn signals_protect_unknown_system_packages() {
        let base = Signals { system: true, ..Signals::default() };
        let cases = [
            Signals { persistent: true, ..base.clone() },
            Signals { app_id: Some(1000), ..base.clone() },
            Signals { code_path: Some("/apex/com.android.foo/app/Foo".into()), ..base.clone() },
            Signals { code_path: Some("/product/overlay/Foo.apk".into()), ..base.clone() },
            Signals { resource_only: true, ..base.clone() },
            Signals { shared_user: Some("android.uid.systemui".into()), ..base.clone() },
            Signals { in_use: true, ..base.clone() },
        ];
        for s in &cases {
            assert_eq!(judge("com.example.thing", s).verdict, Verdict::Protected, "{s:?}");
        }
        assert_eq!(judge("com.example.thing", &base).verdict, Verdict::Unknown);
    }

    #[test]
    fn user_apps_are_never_protected_by_name() {
        let user = Signals::default();
        assert_eq!(judge("com.example.launcher", &user).verdict, Verdict::Unknown);
        let in_use = Signals { in_use: true, ..Signals::default() };
        assert_eq!(judge("com.example.keyboard", &in_use).verdict, Verdict::Protected);
    }

    #[test]
    fn tracking_names_are_suspected() {
        assert_eq!(verdict("com.example.acr.service"), Verdict::Suspected);
        assert_eq!(verdict("com.samba.tv"), Verdict::Suspected);
        // The same name on an app the user installed is just an app.
        let installed = Signals { system: false, ..Signals::default() };
        assert_eq!(judge("com.example.acr.service", &installed).verdict, Verdict::Unknown);
        assert_eq!(verdict("org.example.player"), Verdict::Unknown);
    }

    #[test]
    fn catalog_names_are_valid_and_unique() {
        let mut seen = std::collections::HashSet::new();
        for e in CATALOG {
            assert!(is_valid_package_name(e.package), "{}", e.package);
            assert!(seen.insert(e.package), "duplicate {}", e.package);
            assert!(!e.note.is_empty() && !e.name.is_empty(), "{}", e.package);
            // Protected entries must never carry removal steps.
            assert!(e.verdict != Verdict::Protected || e.before_remove.is_empty(), "{}", e.package);
        }
    }

    #[test]
    fn package_name_validation() {
        assert!(is_valid_package_name("com.netflix.ninja"));
        assert!(!is_valid_package_name("com.x; reboot"));
        assert!(!is_valid_package_name("com.x$(id)"));
        assert!(!is_valid_package_name(""));
    }
}
