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
}

pub static PROVIDERS: &[Provider] = &[
    Provider {
        name: "AdGuard DNS",
        host: "dns.adguard-dns.com",
        blocks: "Ads, trackers and phishing. Fast, with servers worldwide.",
    },
    // Replaces Mullvad, whose public DNS shut down on 2026-11-02.
    Provider {
        name: "DNSForge",
        host: "dnsforge.de",
        blocks: "Ads, trackers and malware. No logs; run independently in Germany, so a little slower.",
    },
    Provider {
        name: "Control D Ads & Tracking",
        host: "p2.freedns.controld.com",
        blocks: "Ads, trackers and malware.",
    },
    Provider {
        name: "AdGuard Family",
        host: "family.adguard-dns.com",
        blocks: "Ads and trackers, plus adult sites, with Safe Search forced on.",
    },
    Provider {
        name: "Quad9",
        host: "dns.quad9.net",
        blocks: "Malware and phishing only. Doesn't block ads.",
    },
];

/// Domains that every blocking provider above blocks.
const AD_TEST_DOMAINS: &[&str] = &["ad.doubleclick.net", "googleads.g.doubleclick.net"];
/// Must always resolve, or the TV has no working DNS.
const CONNECTIVITY_DOMAIN: &str = "connectivitycheck.gstatic.com";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DnsStatus {
    /// `off`, `opportunistic` (the default: encrypted if the network supports it) or `hostname`.
    pub mode: String,
    pub host: Option<String>,
}

impl DnsStatus {
    pub fn active_host(&self) -> Option<&str> {
        if self.mode == "hostname" { self.host.as_deref() } else { None }
    }
    pub fn provider(&self) -> Option<&'static Provider> {
        let host = self.active_host()?;
        PROVIDERS.iter().find(|p| p.host == host)
    }
}

pub fn read_status(sh: &mut dyn Shell) -> Result<DnsStatus> {
    let out = sh.sh("settings get global private_dns_mode; settings get global private_dns_specifier")?;
    let mut lines = out.lines().map(str::trim);
    let mode = match lines.next() {
        Some("null") | Some("") | None => "opportunistic".to_string(),
        Some(m) => m.to_string(),
    };
    let host = lines.next().filter(|h| *h != "null" && !h.is_empty()).map(str::to_string);
    Ok(DnsStatus { mode, host })
}

/// Result of looking a name up through the TV's resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    Blocked,
    Resolved,
}

/// Looks `domain` up through the TV's own resolver (which uses Private DNS), by asking
/// `ping` for one packet. Only the address in its first line matters, not the reply.
fn lookup(sh: &mut dyn Shell, domain: &str) -> Result<Lookup> {
    let out = sh.sh(&format!("ping -c 1 -W 1 {domain} 2>&1"))?;
    Ok(parse_ping(&out))
}

pub fn parse_ping(out: &str) -> Lookup {
    let first = out.lines().next().unwrap_or_default();
    let ip = first.split_once('(').and_then(|(_, r)| r.split_once(')')).map(|(ip, _)| ip.trim());
    match ip {
        Some("0.0.0.0") | Some("::") | Some("127.0.0.1") | Some("::1") | None => Lookup::Blocked,
        Some(_) => Lookup::Resolved,
    }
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
    let internet_ok = lookup(sh, CONNECTIVITY_DOMAIN)? == Lookup::Resolved;
    let mut ads_blocked = 0;
    for d in AD_TEST_DOMAINS {
        if lookup(sh, d)? == Lookup::Blocked {
            ads_blocked += 1;
        }
    }
    Ok(TestResult { internet_ok, ads_blocked, ads_tested: AD_TEST_DOMAINS.len() })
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

/// Connects to `host:853` with toybox's `nc` (on every Android since 6). With stdin
/// closed, `nc` exits 0 as soon as the connection opens, or 1 when `-w` runs out.
pub fn reach(sh: &mut dyn Shell, host: &str) -> Result<Reach> {
    let out = sh.sh(&format!(
        "if toybox nc --help >/dev/null 2>&1; then \
           if toybox nc -w 5 {host} 853 </dev/null >/dev/null 2>&1; then echo open; else echo blocked; fi; \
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
    if !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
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
        let r = test(sh)?;
        if r.internet_ok {
            result = Some(r);
            break;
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

pub fn disable(sh: &mut dyn Shell) -> Result<()> {
    sh.sh("settings put global private_dns_mode opportunistic")?;
    sh.sh("settings delete global private_dns_specifier")?;
    Ok(())
}

fn restore(sh: &mut dyn Shell, s: &DnsStatus) -> Result<()> {
    match &s.host {
        Some(h) if h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') => {
            sh.sh(&format!("settings put global private_dns_specifier {h}"))?;
        }
        _ => {
            sh.sh("settings delete global private_dns_specifier")?;
        }
    }
    let mode = match s.mode.as_str() {
        "off" | "hostname" => s.mode.as_str(),
        _ => "opportunistic",
    };
    sh.sh(&format!("settings put global private_dns_mode {mode}"))?;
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
            assert!(p.host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'));
        }
    }
}
