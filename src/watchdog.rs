//! Keeps AirPlay discoverable and warns about network set-ups that break it.
//!
//! UxPlay registers its service with Windows' Bonjour once. When Wi-Fi drops or Bonjour restarts, the
//! registration can silently disappear while UxPlay keeps running: the iPhone then no longer lists this PC.
//! The watchdog notices with `dns-sd` and restarts the whole program, which registers again.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Whether `name` is currently advertised as an AirPlay receiver on this network. `None` when `dns-sd` is missing.
fn is_registered(name: &str) -> Option<bool> {
    let mut cmd = Command::new("dns-sd");
    cmd.args(["-B", "_airplay._tcp", "local"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = quiet(&mut cmd).spawn().ok()?;
    thread::sleep(Duration::from_secs(4));
    let _ = child.kill();
    let _ = child.wait();
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok();
    Some(lists_instance(&out, name))
}

/// Whether `dns-sd -B _airplay._tcp` output lists this receiver: UxPlay registers `name@<computer name>` (or just
/// `name` with its -nh option). Another receiver whose name merely contains `name`, such as another PC's
/// "scrcpy-ios 2", does not count. A line reads `<time> Add <flags> <if> local. _airplay._tcp. <instance>`.
fn lists_instance(out: &str, name: &str) -> bool {
    let with_host = format!("{name}@");
    out.lines().any(|line| {
        line.split_whitespace().nth(1) == Some("Add")
            && line.split_once("_airplay._tcp.").is_some_and(|(_, rest)| {
                let instance = rest.trim();
                instance == name || instance.starts_with(&with_host)
            })
    })
}

pub fn kill_process(pid: u32) {
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string(), "/F"]).stdout(Stdio::null()).stderr(Stdio::null());
    let _ = quiet(&mut cmd).status();
}

/// Waits until the process `pid` is gone (used after a restart, so two copies never fight over Bluetooth).
pub fn wait_for_exit(pid: u32) {
    for _ in 0..30 {
        let mut cmd = Command::new("tasklist");
        cmd.args(["/FI", &format!("PID eq {pid}"), "/NH"]).stdout(Stdio::piped()).stderr(Stdio::null());
        let alive = quiet(&mut cmd)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().any(|w| w == pid.to_string()))
            .unwrap_or(false);
        if !alive {
            return;
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// Watches the Bonjour registration of `name`. When it is gone for two checks in a row and nobody is mirroring
/// (`mirroring()` false), sets `restart` and stops UxPlay (`uxplay_pid`) so `main` can start over.
pub fn spawn_registration_watch(name: String, uxplay_pid: u32, restart: Arc<AtomicBool>, mirroring: impl Fn() -> bool + Send + 'static) {
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(20));
        let mut missing = 0;
        loop {
            match is_registered(&name) {
                None => {
                    eprintln!("scrcpy-ios: dns-sd not found, cannot watch the Bonjour registration (use --no-reannounce to hide this)");
                    return;
                }
                Some(true) => missing = 0,
                Some(false) if mirroring() => missing = 0,
                Some(false) => {
                    missing += 1;
                    if missing >= 2 {
                        eprintln!("scrcpy-ios: \"{name}\" disappeared from Bonjour (Wi-Fi change?), registering again");
                        restart.store(true, Ordering::SeqCst);
                        kill_process(uxplay_pid);
                        return;
                    }
                }
            }
            thread::sleep(Duration::from_secs(20));
        }
    });
}

/// Prints a hint when virtual network adapters are up: they can make the iPhone receive an address it cannot reach.
pub fn warn_virtual_adapters() {
    thread::spawn(|| {
        let mut cmd = Command::new("powershell");
        cmd.args([
            "-NoProfile",
            "-Command",
            // UTF-8 output: by default it is the console code page (CP949 on Korean Windows) and names like
            // "이더넷" would come out garbled
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Get-NetAdapter | Where-Object { $_.Status -eq 'Up' -and $_.InterfaceDescription -match 'VMware|VirtualBox|Hyper-V|vEthernet|Host-Only' } | ForEach-Object { $_.Name }",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        let Ok(out) = quiet(&mut cmd).output() else { return };
        let names: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        if !names.is_empty() {
            println!("scrcpy-ios: virtual network adapters are enabled: {}", names.join(", "));
            println!("  If the iPhone lists this PC but \"cannot connect\", disable them (Windows adapter settings) and try again.");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // what `dns-sd -B _airplay._tcp local` printed for a registered service
    const OUT: &str = "Browsing for _airplay._tcp.local\n\
Timestamp     A/R Flags if Domain                    Service Type              Instance Name\n\
19:50:44.066  Add     3 80 local.                    _airplay._tcp.            scrcpy-ios 2@OTHER-PC\n\
19:50:44.066  Add     2 21 local.                    _airplay._tcp.            Living Room TV\n";

    #[test]
    fn uxplay_s_name_at_hostname_counts() {
        // what UxPlay registers by default: the name, '@', the computer name
        let out = "19:50:44.066  Add     2 21 local.                    _airplay._tcp.            scrcpy-ios@DESKTOP-1\n";
        assert!(lists_instance(out, "scrcpy-ios"));
    }

    #[test]
    fn only_this_name_counts() {
        assert!(lists_instance(OUT, "scrcpy-ios 2"));
        assert!(lists_instance(OUT, "Living Room TV"));
        assert!(!lists_instance(OUT, "scrcpy-ios"), "another PC's \"scrcpy-ios 2\" is not this one");
        assert!(!lists_instance(OUT, "TV"));
    }

    #[test]
    fn a_removed_instance_does_not_count() {
        let out = "10:00:00.000  Rmv     0 21 local.                    _airplay._tcp.            scrcpy-ios\n";
        assert!(!lists_instance(out, "scrcpy-ios"));
    }
}
