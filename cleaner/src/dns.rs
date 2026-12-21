//! OS-wide ad and tracker blocking through Android's Private DNS.
//!
//! Every app's DNS lookups go through the system resolver, so pointing Private DNS
//! (DNS-over-TLS) at a filtering resolver blocks ad and tracking domains for the whole
//! TV: no VPN, nothing running in the background and no battery or memory cost. Apps
//! that bring their own DNS skip it, and ads served from the same domain as the video
//! (YouTube) can't be told apart by DNS.

use std::thread::sleep;
use std::time::Duration;

use anyhow::{Result, bail};

use crate::scan::Shell;

pub struct Provider {
    pub name: &'static str,
    pub host: &'static str,
    pub blocks: &'static str,
    /// False for a resolver that only filters malware, so its test expects ads through.
    pub blocks_ads: bool,
}

pub static PROVIDERS: &[Provider] = &[
    Provider {
        name: "AdGuard DNS",
        host: "dns.adguard-dns.com",
        blocks: "Ads, trackers and phishing. Fast, with servers worldwide.",
        blocks_ads: true,
    },
    // Replaces Mullvad, whose public DNS shut down on 2026-11-02.
    Provider {
        name: "DNSForge",
        host: "dnsforge.de",
        blocks: "Ads, trackers and malware. No logs; run independently in Germany, so a little slower.",
        blocks_ads: true,
    },
    Provider {
        name: "Control D Ads & Tracking",
        host: "p2.freedns.controld.com",
        blocks: "Ads, trackers and malware.",
        blocks_ads: true,
    },
    Provider {
        name: "AdGuard Family",
        host: "family.adguard-dns.com",
        blocks: "Ads and trackers, plus adult sites, with Safe Search forced on.",
        blocks_ads: true,
    },
    Provider {
        name: "Quad9",
        host: "dns.quad9.net",
        blocks: "Malware and phishing only. Doesn't block ads.",
        blocks_ads: false,
    },
];

/// Domains that every blocking provider above blocks.
const AD_TEST_DOMAINS: &[&str] = &["ad.doubleclick.net", "googleads.g.doubleclick.net"];
/// Must always resolve, or the TV has no working DNS.
const CONNECTIVITY_DOMAIN: &str = "connectivitycheck.gstatic.com";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DnsStatus {
    /// `off`, `opportunistic` (encrypted if the network supports it) or `hostname`.
    /// `None` when it was never set, so the TV uses its own default; that's kept apart
    /// from an explicit `opportunistic` so it can be put back exactly.
    pub mode: Option<String>,
    pub host: Option<String>,
}

impl DnsStatus {
    pub fn active_host(&self) -> Option<&str> {
        if self.mode.as_deref() == Some("hostname") { self.host.as_deref() } else { None }
    }
    pub fn provider(&self) -> Option<&'static Provider> {
        let host = self.active_host()?;
        PROVIDERS.iter().find(|p| p.host == host)
    }
}

pub fn read_status(sh: &mut dyn Shell) -> Result<DnsStatus> {
    let out = sh.sh("settings get global private_dns_mode; settings get global private_dns_specifier")?;
    let mut lines = out.lines().map(str::trim);
    let mut value = || lines.next().filter(|v| *v != "null" && !v.is_empty()).map(str::to_string);
    let mode = value();
    let host = value();
    Ok(DnsStatus { mode, host })
}

/// Result of looking a name up through the TV's resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    Blocked,
    Resolved,
    /// `ping` itself failed, so nothing is known about DNS.
    Unknown,
}

/// Looks `domain` up through the TV's own resolver (which uses Private DNS), by asking
/// `ping` for one packet. Only the address in its first line matters, not the reply.
fn lookup(sh: &mut dyn Shell, domain: &str) -> Result<Lookup> {
    let out = sh.sh(&format!("ping -c 1 -W 1 {domain} 2>&1"))?;
    let lookup = parse_ping(&out);
    if lookup == Lookup::Unknown {
        log::warn!("ping {domain} gave no answer about DNS: {}", out.trim());
    }
    Ok(lookup)
}

/// Reads `ping`'s first line: `PING host (address) ...` when the name resolved, or an
/// error naming the lookup when it didn't. Blockers answer with an address like 0.0.0.0.
pub fn parse_ping(out: &str) -> Lookup {
    let first = out.lines().next().unwrap_or_default().trim();
    if let Some(rest) = first.strip_prefix("PING ") {
        let ip = rest.split_once('(').and_then(|(_, r)| r.split_once(')')).map(|(ip, _)| ip.trim());
        return match ip {
            Some("0.0.0.0" | "::" | "127.0.0.1" | "::1") => Lookup::Blocked,
            Some(_) => Lookup::Resolved,
            None => Lookup::Unknown,
        };
    }
    let first = first.to_ascii_lowercase();
    let lookup_failed = [
        "unknown host",
        "not known",
        "no address associated",
        "name resolution",
        "bad address",
    ]
    .iter()
    .any(|m| first.contains(m));
    // Anything else (no permission to ping, say) says nothing about DNS.
    if lookup_failed { Lookup::Blocked } else { Lookup::Unknown }
}

#[derive(Debug, Clone)]
pub struct TestResult {
    pub internet_ok: bool,
    pub ads_blocked: usize,
    pub ads_tested: usize,
}

impl TestResult {
    pub fn summary(&self) -> String {
        if !self.internet_ok {
            return "DNS isn't working: websites can't be found.".into();
        }
        format!(
            "Internet works. {} of {} ad test domains blocked.",
            self.ads_blocked, self.ads_tested
        )
    }
}

pub fn test(sh: &mut dyn Shell) -> Result<TestResult> {
    let ads_tested = AD_TEST_DOMAINS.len();
    match lookup(sh, CONNECTIVITY_DOMAIN)? {
        Lookup::Resolved => {}
        Lookup::Blocked => return Ok(TestResult { internet_ok: false, ads_blocked: 0, ads_tested }),
        // Blocked names would fail the same way, so the ad lookups wouldn't tell us anything.
        Lookup::Unknown => bail!("this TV's `ping` doesn't work, so DNS can't be tested"),
    }
    let mut ads_blocked = 0;
    for d in AD_TEST_DOMAINS {
        if lookup(sh, d)? == Lookup::Blocked {
            ads_blocked += 1;
        }
    }
    Ok(TestResult { internet_ok: true, ads_blocked, ads_tested })
}

/// Whether the TV can open a connection to `host` on port 853, where Private DNS
/// (DNS-over-TLS) listens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    Open,
    Blocked,
    /// The TV has no `nc` to check with.
    Unknown,
}

/// Connects to `host:853` with toybox's `nc` (on every Android since 6). `nc` exits 1
/// when `-w 5` runs out before the connection opens. Once it's open, `nc` waits for the
/// server to hang up, which a server may never do, so `timeout` stops it after 10
/// seconds: its exit code 124 then means "connected". (`timeout --help` fails even
/// where `timeout` exists, so it's checked by running it.)
pub fn reach(sh: &mut dyn Shell, host: &str) -> Result<Reach> {
    let out = sh.sh(&format!(
        "if toybox nc --help >/dev/null 2>&1; then \
           t=; timeout 1 true >/dev/null 2>&1 && t='timeout 10'; \
           $t toybox nc -w 5 {host} 853 </dev/null >/dev/null 2>&1; \
           case $? in 0|124) echo open;; *) echo blocked;; esac; \
         else echo unknown; fi"
    ))?;
    Ok(parse_reach(&out))
}

pub fn parse_reach(out: &str) -> Reach {
    match out.trim() {
        "open" => Reach::Open,
        "blocked" => Reach::Blocked,
        _ => Reach::Unknown,
    }
}

/// Switches Private DNS to `host`, then checks the TV can still look names up. If it
/// can't (some networks block DNS-over-TLS on port 853), it switches back, so the TV
/// never ends up without internet. A server the TV can't even connect to is caught
/// before anything changes.
pub fn enable(sh: &mut dyn Shell, host: &str) -> Result<TestResult> {
    if !valid_host(host) {
        bail!("bad DNS host name");
    }
    if reach(sh, host)? == Reach::Blocked {
        bail!(
            "{host} isn't answering: connections to it on port 853 time out. The service may be \
             down or shut down, or this network blocks it. Your DNS setting wasn't changed. \
             Try another blocker."
        );
    }
    let before = read_status(sh)?;
    sh.sh(&format!("settings put global private_dns_specifier {host}"))?;
    sh.sh("settings put global private_dns_mode hostname")?;

    // Android validates the new server in the background; give it a moment.
    let mut result = None;
    for wait in [3, 4, 6] {
        sleep(Duration::from_secs(wait));
        match test(sh) {
            Ok(r) if r.internet_ok => {
                result = Some(r);
                break;
            }
            Ok(_) => {}
            // Never leave the TV on a server that wasn't shown to work.
            Err(e) => {
                let _ = restore(sh, &before);
                return Err(e.context("the previous DNS setting was put back"));
            }
        }
    }
    match result {
        Some(r) => Ok(r),
        None => {
            restore(sh, &before)?;
            bail!(
                "{host} couldn't be reached from this network (it may block encrypted DNS on port 853), \
                 so the previous DNS setting was put back."
            )
        }
    }
}

/// Host names go into shell commands, so only plain names are accepted.
fn valid_host(host: &str) -> bool {
    !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

pub fn disable(sh: &mut dyn Shell) -> Result<()> {
    sh.sh("settings put global private_dns_mode opportunistic")?;
    sh.sh("settings delete global private_dns_specifier")?;
    Ok(())
}

/// Puts back the setting `read_status` saw, as exactly as it can.
fn restore(sh: &mut dyn Shell, s: &DnsStatus) -> Result<()> {
    let host = s.host.as_deref().filter(|h| valid_host(h));
    match host {
        Some(h) => sh.sh(&format!("settings put global private_dns_specifier {h}"))?,
        None => sh.sh("settings delete global private_dns_specifier")?,
    };
    match s.mode.as_deref() {
        // Never set before: delete it again, so the TV goes back to its own default.
        None => sh.sh("settings delete global private_dns_mode")?,
        Some(mode @ "off") => sh.sh(&format!("settings put global private_dns_mode {mode}"))?,
        // `hostname` without a usable host would leave the TV with no DNS at all.
        Some("hostname") if host.is_some() => sh.sh("settings put global private_dns_mode hostname")?,
        Some(_) => sh.sh("settings put global private_dns_mode opportunistic")?,
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_parsing() {
        assert_eq!(parse_ping("PING ad.doubleclick.net (0.0.0.0) 56(84) bytes of data."), Lookup::Blocked);
        assert_eq!(parse_ping("ping: unknown host ad.doubleclick.net"), Lookup::Blocked);
        assert_eq!(parse_ping("PING google.com (142.250.72.14) 56(84) bytes of data.\n"), Lookup::Resolved);
        assert_eq!(parse_ping("ping: x.example: No address associated with hostname"), Lookup::Blocked);
        // A broken ping says nothing about DNS.
        assert_eq!(parse_ping("ping: socket: Operation not permitted"), Lookup::Unknown);
        assert_eq!(parse_ping(""), Lookup::Unknown);
    }

    #[test]
    fn status_keeps_an_unset_mode_apart() {
        struct Out(&'static str);
        impl Shell for Out {
            fn sh(&mut self, _: &str) -> Result<String> {
                Ok(self.0.into())
            }
            fn install_apk(&mut self, _: &[u8]) -> Result<String> {
                unreachable!()
            }
        }
        let unset = read_status(&mut Out("null\nnull\n")).unwrap();
        assert_eq!(unset, DnsStatus { mode: None, host: None });
        let set = read_status(&mut Out("hostname\ndnsforge.de\n")).unwrap();
        assert_eq!(set.active_host(), Some("dnsforge.de"));
        assert_eq!(set.provider().map(|p| p.name), Some("DNSForge"));
    }

    #[test]
    fn reach_parsing() {
        assert_eq!(parse_reach("open\n"), Reach::Open);
        assert_eq!(parse_reach("blocked"), Reach::Blocked);
        assert_eq!(parse_reach("unknown"), Reach::Unknown);
        assert_eq!(parse_reach("/system/bin/sh: toybox: not found"), Reach::Unknown);
    }

    #[test]
    fn hosts_are_valid() {
        for p in PROVIDERS {
            assert!(valid_host(p.host));
        }
    }
}
