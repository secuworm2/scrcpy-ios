//! `--doctor`: checks this PC for the problems that keep the iPhone from finding or controlling it.
//!
//! Each of these cost real debugging time (see README "Troubleshooting"): Bonjour missing or stopped, Intel Wi-Fi
//! "Packet Coalescing" dropping the iPhone's mDNS queries, virtual adapters advertising an unreachable address,
//! a Public network profile or a firewall rule blocking UxPlay, a Bluetooth adapter without the LE peripheral role.

use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Problem,
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub level: Level,
    pub text: String,
    /// What to do about it.
    pub fix: Option<String>,
}

fn ok(text: impl Into<String>) -> Finding {
    Finding { level: Level::Ok, text: text.into(), fix: None }
}

fn warn(text: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding { level: Level::Warn, text: text.into(), fix: Some(fix.into()) }
}

fn problem(text: impl Into<String>, fix: impl Into<String>) -> Finding {
    Finding { level: Level::Problem, text: text.into(), fix: Some(fix.into()) }
}

/// One PowerShell run that prints `key=value` lines; all queries are read-only.
/// The output is UTF-8: by default PowerShell writes the console code page (CP949 on Korean Windows), which garbles
/// adapter names such as "이더넷" and paths with non-ASCII folder names.
const PROBE: &str = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference = 'SilentlyContinue'
$s = Get-Service -Name 'Bonjour Service'
if ($s) { "bonjour=" + $s.Status } else { "bonjour=missing" }
if (Get-Command dns-sd.exe) { "dnssd=yes" } else { "dnssd=no" }
Get-NetAdapter | Where-Object { $_.Status -eq 'Up' -and $_.InterfaceDescription -match 'VMware|VirtualBox|Hyper-V|vEthernet|Host-Only' } | ForEach-Object { "virtual=" + $_.Name }
Get-NetAdapter -Physical | Where-Object { $_.Status -eq 'Up' } | ForEach-Object {
  $p = Get-NetAdapterAdvancedProperty -Name $_.Name -RegistryKeyword '*PacketCoalescing'
  if ($p) { "coalescing=" + $_.Name + "|" + ($p.RegistryValue -join '') }
}
Get-NetConnectionProfile | ForEach-Object { "profile=" + $_.InterfaceAlias + "|" + $_.NetworkCategory }
Get-NetFirewallProfile | ForEach-Object { "firewall=" + $_.Name + "|" + $_.Enabled }
$rules = Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules'
$rules.PSObject.Properties | Where-Object { $_.Value -is [string] -and $_.Value -match 'uxplay\.exe' } | ForEach-Object { "fwrule=" + $_.Value }
"#;

fn run_probe() -> Option<String> {
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", PROBE]).stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = cmd.output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A Windows Firewall rule string: `v2.30|Action=Allow|Active=TRUE|Dir=In|Profile=Private|App=...|...`.
struct Rule {
    allow: bool,
    active: bool,
    inbound: bool,
    /// Profiles the rule applies to, lowercase; empty means all.
    profiles: Vec<String>,
    app: String,
}

fn parse_rule(s: &str) -> Rule {
    let mut r = Rule { allow: false, active: false, inbound: false, profiles: Vec::new(), app: String::new() };
    for field in s.split('|') {
        match field.split_once('=') {
            Some(("Action", v)) => r.allow = v.eq_ignore_ascii_case("allow"),
            Some(("Active", v)) => r.active = v.eq_ignore_ascii_case("true"),
            Some(("Dir", v)) => r.inbound = v.eq_ignore_ascii_case("in"),
            Some(("Profile", v)) => r.profiles.push(v.to_ascii_lowercase()),
            Some(("App", v)) => r.app = v.to_string(),
            _ => {}
        }
    }
    r
}

fn applies_to(rule: &Rule, profile: &str) -> bool {
    rule.profiles.is_empty() || rule.profiles.iter().any(|p| p == profile)
}

/// Turns the probe output into findings. `uxplay` is the bundled UxPlay the firewall rules are checked for.
fn evaluate(probe: &str, uxplay: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    let values = |key: &str| -> Vec<String> {
        probe
            .lines()
            .filter_map(|l| l.trim().strip_prefix(key).and_then(|v| v.strip_prefix('=')).map(str::to_string))
            .collect()
    };

    match values("bonjour").first().map(String::as_str) {
        Some("Running") => out.push(ok("Bonjour service is running")),
        Some("missing") | None => out.push(problem(
            "Bonjour is not installed: AirPlay discovery needs it",
            "install Apple's Bonjour (\"Bonjour Print Services for Windows\", or iTunes), then run this again",
        )),
        Some(state) => out.push(problem(
            format!("Bonjour service is {state}"),
            "start it: Services -> \"Bonjour Service\" -> Start (or `Restart-Service 'Bonjour Service'` as administrator)",
        )),
    }
    if values("dnssd").first().map(String::as_str) != Some("yes") {
        out.push(warn(
            "dns-sd.exe is not available: the check that keeps this PC in the iPhone's list is off",
            "it comes with Bonjour; without it, restart the program if the PC drops out of the Screen Mirroring list",
        ));
    }

    let virtual_adapters = values("virtual");
    if virtual_adapters.is_empty() {
        out.push(ok("no virtual network adapters are enabled"));
    } else {
        out.push(warn(
            format!("virtual network adapters are enabled: {}", virtual_adapters.join(", ")),
            "they can give the iPhone an address it cannot reach (\"cannot connect\"): disable them in Windows network \
             adapter settings while mirroring",
        ));
    }

    for entry in values("coalescing") {
        let (name, value) = entry.split_once('|').unwrap_or((&entry, ""));
        if value.trim() == "1" {
            out.push(warn(
                format!("\"Packet Coalescing\" is on for {name}: the iPhone's discovery queries may never arrive"),
                format!(
                    "as administrator: Set-NetAdapterAdvancedProperty -Name '{name}' -RegistryKeyword '*PacketCoalescing' \
                     -RegistryValue 0   (Device Manager -> the adapter -> Advanced -> Packet Coalescing -> Disabled)"
                ),
            ));
        } else {
            out.push(ok(format!("\"Packet Coalescing\" is off for {name}")));
        }
    }

    let firewall_on: Vec<String> = values("firewall")
        .iter()
        .filter_map(|e| e.split_once('|'))
        .filter(|(_, enabled)| enabled.trim().eq_ignore_ascii_case("true"))
        .map(|(name, _)| name.trim().to_ascii_lowercase())
        .collect();
    let rules: Vec<Rule> = values("fwrule").iter().map(|r| parse_rule(r)).collect();
    let ours = |r: &&Rule| r.app.eq_ignore_ascii_case(&uxplay.to_string_lossy());
    for entry in values("profile") {
        let (alias, category) = entry.split_once('|').unwrap_or((&entry, ""));
        let profile = match category.trim() {
            "DomainAuthenticated" => "domain",
            "Private" => "private",
            _ => "public",
        };
        if profile == "public" {
            out.push(warn(
                format!("network \"{alias}\" is set to Public: Windows Firewall is strictest there"),
                format!("if this is your home or office network, make it private: Set-NetConnectionProfile -InterfaceAlias '{alias}' -NetworkCategory Private"),
            ));
        } else {
            out.push(ok(format!("network \"{alias}\" is a {profile} network")));
        }
        if !firewall_on.iter().any(|p| p == profile) {
            out.push(ok(format!("Windows Firewall is off for \"{alias}\"")));
            continue;
        }
        let blocked = rules.iter().filter(ours).any(|r| r.active && r.inbound && !r.allow && applies_to(r, profile));
        let allowed = rules.iter().filter(ours).any(|r| r.active && r.inbound && r.allow && applies_to(r, profile));
        if blocked {
            out.push(problem(
                format!("Windows Firewall blocks UxPlay on \"{alias}\" ({profile} network)"),
                "Windows Security -> Firewall -> Allow an app through firewall: allow uxplay.exe, or delete its block rule",
            ));
        } else if allowed {
            out.push(ok(format!("Windows Firewall allows UxPlay on \"{alias}\"")));
        } else {
            out.push(warn(
                format!("no Windows Firewall rule for UxPlay on \"{alias}\" ({profile} network) yet"),
                "Windows asks the first time it runs: choose Allow. If the iPhone lists the PC but cannot connect, add \
                 uxplay.exe under \"Allow an app through firewall\"",
            ));
        }
    }
    out
}

/// Runs every check. `uxplay` is the bundled UxPlay, `gain` the pointer calibration file.
pub fn run(uxplay: &Path, gain: &Path) -> Vec<Finding> {
    let mut out = match run_probe() {
        Some(probe) => evaluate(&probe, uxplay),
        None => vec![warn("could not run PowerShell for the network checks", "run this from a normal Windows account")],
    };
    #[cfg(windows)]
    match crate::ble::adapter_check() {
        Ok(()) => out.push(ok("Bluetooth can act as a mouse and keyboard (LE peripheral role)")),
        Err(e) => out.push(problem(
            format!("Bluetooth control is not possible: {e}"),
            "turn Bluetooth on; without the LE peripheral role, mirroring still works but not mouse / keyboard control",
        )),
    }
    if gain.is_file() {
        out.push(ok("the pointer is calibrated"));
    } else {
        out.push(warn(
            "the pointer is not calibrated yet: clicks may land off target",
            "with mirroring on, use the tray menu \"Calibrate pointer\" (or run with --calibrate)",
        ));
    }
    out
}

/// Findings as text for the console or a message box.
pub fn report(findings: &[Finding]) -> String {
    let mut s = String::new();
    for f in findings {
        let tag = match f.level {
            Level::Ok => "ok  ",
            Level::Warn => "WARN",
            Level::Problem => "FAIL",
        };
        s.push_str(&format!("[{tag}] {}\n", f.text));
        if let Some(fix) = &f.fix {
            s.push_str(&format!("       -> {fix}\n"));
        }
    }
    let worst = findings.iter().map(|f| f.level).max_by_key(|l| *l as u8).unwrap_or(Level::Ok);
    s.push_str(match worst {
        Level::Ok => "\nEverything looks fine.\n",
        Level::Warn => "\nSome things may get in the way (WARN).\n",
        Level::Problem => "\nSomething needs fixing first (FAIL).\n",
    });
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const UX: &str = r"C:\app\uxplay\uxplay.exe";

    fn levels(probe: &str) -> Vec<(Level, String)> {
        evaluate(probe, Path::new(UX)).into_iter().map(|f| (f.level, f.text)).collect()
    }

    #[test]
    fn a_healthy_pc_has_no_warnings() {
        let probe = format!(
            "bonjour=Running\ndnssd=yes\ncoalescing=Wi-Fi|0\nprofile=Wi-Fi|Private\nfirewall=Private|True\n\
             fwrule=v2.30|Action=Allow|Active=TRUE|Dir=In|Protocol=6|Profile=Private|App={UX}|Name=uxplay|\n"
        );
        assert!(levels(&probe).iter().all(|(l, _)| *l == Level::Ok), "{:?}", levels(&probe));
    }

    #[test]
    fn the_problems_met_while_building_this_are_reported() {
        let probe = "bonjour=Stopped\ndnssd=no\nvirtual=VMware Network Adapter VMnet1\ncoalescing=Wi-Fi|1\n\
                     profile=Wi-Fi|Public\nfirewall=Public|True\n";
        let found = levels(probe);
        let has = |needle: &str| found.iter().any(|(_, t)| t.contains(needle));
        assert!(has("Bonjour service is Stopped"));
        assert!(has("dns-sd.exe"));
        assert!(has("VMnet1"));
        assert!(has("Packet Coalescing"));
        assert!(has("set to Public"));
        assert!(has("no Windows Firewall rule"));
    }

    #[test]
    fn a_block_rule_for_uxplay_is_a_problem_and_other_apps_rules_do_not_count() {
        let probe = format!(
            "bonjour=Running\ndnssd=yes\nprofile=Wi-Fi|Private\nfirewall=Private|True\n\
             fwrule=v2.30|Action=Block|Active=TRUE|Dir=In|Profile=Private|App={UX}|\n\
             fwrule=v2.30|Action=Allow|Active=TRUE|Dir=In|Profile=Private|App=C:\\other\\uxplay.exe|\n"
        );
        let found = levels(&probe);
        assert!(found.iter().any(|(l, t)| *l == Level::Problem && t.contains("blocks UxPlay")), "{found:?}");
    }

    #[test]
    fn firewall_off_needs_no_rule() {
        let probe = "bonjour=Running\ndnssd=yes\nprofile=Wi-Fi|Private\nfirewall=Private|False\n";
        assert!(levels(probe).iter().all(|(l, _)| *l == Level::Ok));
    }
}
