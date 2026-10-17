//! scrcpy-ios: launcher that runs a bundled UxPlay (AirPlay receiver) with
//! low-latency defaults tuned for Windows (D3D11 hardware decode, no A/V sync),
//! and optionally forwards mouse input on the mirror window to the iPhone (WebDriverAgent).

mod ble;
mod calibrate;
#[cfg(windows)]
mod capture;
mod gain;
mod keymap;
#[cfg(windows)]
mod keys;
mod nav;
mod pointer;
mod tools;
mod touch;
mod watchdog;
mod wda;

use std::env;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;

const USAGE: &str = "\
scrcpy-ios - mirror an iPhone screen to this PC (AirPlay, via UxPlay)

USAGE:
    scrcpy-ios [OPTIONS] [-- <extra uxplay args>]

OPTIONS:
    -n, --name <NAME>     Name shown in the iPhone's Screen Mirroring list
                          (default: scrcpy-ios)
        --fps <N>         Maximum frame rate (default: 60)
        --software        Use software H.264 decoding (if hardware decode fails)
        --sync            Keep audio/video timestamp sync (adds latency)
        --sink <NAME>     GStreamer video sink (default: d3d11videosink)
        --decoder <NAME>  GStreamer H.264 decoder (default: d3d11h264dec)
        --debug           Print UxPlay debug output
        --no-reannounce   Do not watch the Bonjour registration. By default, if this PC drops out of the iPhone's
                          Screen Mirroring list (Wi-Fi change, Bonjour restart), the program restarts itself.
    -h, --help            Show this help
    -V, --version         Show version

MOUSE CONTROL over Bluetooth (optional, real press / drag; needs AssistiveTouch on the iPhone):
        --ble-mouse           Show this PC to the iPhone as a Bluetooth mouse and drive its pointer
                              from the mouse on the mirror window. Pair once: iPhone Settings ->
                              Bluetooth -> this PC; Settings -> Accessibility -> Touch ->
                              AssistiveTouch on.
        --keyboard            Also act as a Bluetooth keyboard: while the mirror window has focus, keys typed
                              on this PC go to the iPhone, like a Bluetooth keyboard: the
                              on-screen keyboard hides, and the Han/Eng key (sent as Ctrl+Space) or Caps Lock
                              switches between Korean and English (add a Korean keyboard on the iPhone).
                              Alt+Tab, Alt+F4, Alt+Enter and the Windows key stay with Windows. The first time,
                              forget this PC in the iPhone's Bluetooth list and pair again.
        --keyboard-country <N>  HID country code the keyboard reports (default 33 = US; 0 = none).
                              Takes effect when the iPhone reconnects.
        --calibrate           Measure how far the iPhone's pointer moves (it depends on Settings ->
                              Accessibility -> Touch -> AssistiveTouch -> Tracking Sensitivity) and save
                              it. Run once after mirroring starts, and again after changing that slider.
                              Keep the mirror window uncovered for about a minute.

TOUCH CONTROL via WebDriverAgent (optional, needs WDA sideloaded on the iPhone, see README):
        --touch               Control the iPhone with the mouse on the mirror window
        --wda-bundle <ID>     Bundle ID of the installed WebDriverAgent runner
                              (or set SCRCPY_IOS_WDA_BUNDLE)
        --ios-tool <PATH>     Path to go-ios ios.exe (default: ./tools/ios.exe)
        --long-press-ms <N>   How long a long-press is held on the iPhone (default: 1000).
                              WDA replays a whole press, so the finger lifts after N ms even if
                              the mouse is still held.

On the iPhone: Control Center -> Screen Mirroring -> choose the name above.
Keep the iPhone screen on (Settings -> Display & Brightness -> Auto-Lock).
";

struct Config {
    name: String,
    fps: u32,
    software: bool,
    sync: bool,
    sink: String,
    decoder: String,
    debug: bool,
    reannounce: bool,
    touch: bool,
    ble_mouse: bool,
    calibrate: bool,
    keyboard: bool,
    keyboard_country: u8,
    wda_bundle: Option<String>,
    ios_tool: Option<PathBuf>,
    long_press_ms: u32,
    extra: Vec<String>,
}

enum Parsed {
    Run(Config),
    Exit(ExitCode),
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Parsed, String> {
    let mut cfg = Config {
        name: "scrcpy-ios".into(),
        fps: 60,
        software: false,
        sync: false,
        sink: "d3d11videosink".into(),
        decoder: "d3d11h264dec".into(),
        debug: false,
        reannounce: true,
        touch: false,
        ble_mouse: false,
        calibrate: false,
        keyboard: false,
        keyboard_country: 0x21,
        wda_bundle: env::var("SCRCPY_IOS_WDA_BUNDLE").ok().filter(|s| !s.is_empty()),
        ios_tool: None,
        long_press_ms: touch::DEFAULT_LONG_PRESS_MS,
        extra: Vec::new(),
    };
    let mut args = args;
    while let Some(arg) = args.next() {
        let mut value = |flag: &str| args.next().ok_or_else(|| format!("{flag} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return Ok(Parsed::Exit(ExitCode::SUCCESS));
            }
            "-V" | "--version" => {
                println!("scrcpy-ios {}", env!("CARGO_PKG_VERSION"));
                return Ok(Parsed::Exit(ExitCode::SUCCESS));
            }
            "-n" | "--name" => cfg.name = value("--name")?,
            "--fps" => {
                cfg.fps = value("--fps")?
                    .parse()
                    .map_err(|_| "--fps must be a positive integer".to_string())?;
                if cfg.fps == 0 {
                    return Err("--fps must be a positive integer".into());
                }
            }
            "--software" => cfg.software = true,
            "--sync" => cfg.sync = true,
            "--sink" => cfg.sink = value("--sink")?,
            "--decoder" => cfg.decoder = value("--decoder")?,
            "--debug" => cfg.debug = true,
            "--no-reannounce" => cfg.reannounce = false,
            "--touch" => cfg.touch = true,
            "--ble-mouse" => cfg.ble_mouse = true,
            "--calibrate" => cfg.calibrate = true,
            "--keyboard" => cfg.keyboard = true,
            "--keyboard-country" => {
                let v = value("--keyboard-country")?;
                cfg.keyboard_country = match v.strip_prefix("0x") {
                    Some(hex) => u8::from_str_radix(hex, 16),
                    None => v.parse(),
                }
                .map_err(|_| "--keyboard-country must be a HID country code (0-255, or 0x..)".to_string())?;
            }
            "--wda-bundle" => cfg.wda_bundle = Some(value("--wda-bundle")?),
            "--ios-tool" => cfg.ios_tool = Some(PathBuf::from(value("--ios-tool")?)),
            "--long-press-ms" => {
                cfg.long_press_ms = value("--long-press-ms")?
                    .parse()
                    .ok()
                    .filter(|ms| (500..=5000).contains(ms))
                    .ok_or_else(|| "--long-press-ms must be between 500 and 5000".to_string())?;
            }
            "--" => {
                cfg.extra.extend(args.by_ref());
                break;
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if cfg.touch && cfg.wda_bundle.is_none() {
        return Err("--touch needs --wda-bundle <ID> (or SCRCPY_IOS_WDA_BUNDLE)".into());
    }
    if cfg.keyboard && !cfg.ble_mouse {
        return Err("--keyboard needs --ble-mouse".into());
    }
    if cfg.calibrate && !cfg.ble_mouse {
        return Err("--calibrate needs --ble-mouse".into());
    }
    if cfg.touch && cfg.ble_mouse {
        return Err("--touch (WebDriverAgent) and --ble-mouse cannot be used together".into());
    }
    if (cfg.touch || cfg.ble_mouse) && cfg.sink != "d3d11videosink" {
        return Err("mouse control currently requires the default --sink d3d11videosink".into());
    }
    Ok(Parsed::Run(cfg))
}

fn exe_dir() -> Option<PathBuf> {
    env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Looks for the bundled `uxplay.exe`: `<exe dir>/uxplay/uxplay.exe`, then `<exe dir>/uxplay.exe`.
fn find_uxplay() -> Option<PathBuf> {
    let dir = exe_dir()?;
    [dir.join("uxplay").join("uxplay.exe"), dir.join("uxplay.exe")]
        .into_iter()
        .find(|p| p.is_file())
}

fn build_command(uxplay: &Path, cfg: &Config) -> Command {
    let root = uxplay.parent().unwrap_or(Path::new("."));
    let mut cmd = Command::new(uxplay);
    cmd.args(["-n", &cfg.name, "-vs", &cfg.sink]);
    if cfg.software {
        cmd.arg("-avdec");
    } else {
        cmd.args(["-vd", &cfg.decoder]);
    }
    if !cfg.sync {
        cmd.args(["-vsync", "no"]);
    }
    cmd.args(["-fps", &cfg.fps.to_string(), "-nohold"]);
    if cfg.debug {
        cmd.arg("-d");
    }
    cmd.args(&cfg.extra);

    // Make the bundle self-contained: DLLs and GStreamer plugins come from our folder only.
    let plugins = root.join("lib").join("gstreamer-1.0");
    if plugins.is_dir() {
        cmd.env("GST_PLUGIN_SYSTEM_PATH_1_0", &plugins)
            .env("GST_PLUGIN_PATH_1_0", &plugins)
            .env("GST_REGISTRY_1_0", root.join("gst-registry.bin"));
    }
    let mut path = std::ffi::OsString::from(root);
    if let Some(old) = env::var_os("PATH") {
        path.push(";");
        path.push(old);
    }
    cmd.env("PATH", path);
    if cfg.touch || cfg.ble_mouse {
        cmd.env("SCRCPY_IOS_NAV", "1");
    }
    cmd
}

#[cfg(windows)]
fn set_console_title(title: &str) {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleTitleW(title: *const u16) -> i32;
    }
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 string that outlives the call.
    unsafe {
        SetConsoleTitleW(wide.as_ptr());
    }
}

#[cfg(not(windows))]
fn set_console_title(_title: &str) {}

fn data_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(exe_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("scrcpy-ios")
}

/// Waits for the mirror window, then measures the pointer gain and hands it to the pointer worker.
#[cfg(windows)]
fn spawn_calibration(
    pid: u32,
    mouse: std::sync::Arc<ble::BleMouse>,
    control: std::sync::Arc<pointer::Control>,
    path: PathBuf,
) {
    use std::time::Duration;
    thread::spawn(move || {
        ble::init_thread();
        println!("scrcpy-ios: calibration starts once the iPhone is mirroring and connected over Bluetooth");
        let hwnd = loop {
            if let Some(h) = capture::find_window(pid) {
                break h;
            }
            thread::sleep(Duration::from_millis(500));
        };
        while !mouse.is_connected() {
            thread::sleep(Duration::from_millis(500));
        }
        // The window is resized to the video's shape shortly after mirroring starts: wait until it holds still.
        let mut size = capture::client_size(hwnd);
        let mut steady_since = std::time::Instant::now();
        while steady_since.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(250));
            let now = capture::client_size(hwnd);
            if now != size {
                size = now;
                steady_since = std::time::Instant::now();
            }
        }
        let mut attempt = 1;
        loop {
            control.begin_calibration();
            thread::sleep(Duration::from_millis(600));
            let _ = mouse.send(0, 0, 0, 0);
            println!("scrcpy-ios: calibrating the pointer (attempt {attempt}), about a minute. Keep the mirror window");
            println!("  open and do not touch the iPhone or the mouse. Close Control Center and show a light, still");
            println!("  screen on the iPhone (the Settings list works well).");
            let mut shot = capture::WindowShot::new(hwnd);
            let mut send = |dx: i8, dy: i8| mouse.send(0, dx, dy, 0);
            let params = calibrate::Params { settle: Duration::from_millis(600), gap: Duration::from_millis(8) };
            match calibrate::run(&mut shot, &mut send, &mut |m| println!("scrcpy-ios: {m}"), &params) {
                Ok(out) if out.mean_error <= 0.05 => {
                    let quality = if out.mean_error <= 0.015 { "good" } else { "rough, try again on a lighter, stiller screen" };
                    println!("scrcpy-ios: calibration done, check moves were off by {:.1} % of the width on average ({quality})", out.mean_error * 100.0);
                    match out.gain.save(&path) {
                        Ok(()) => println!("scrcpy-ios: saved to {}", path.display()),
                        Err(e) => eprintln!("scrcpy-ios: could not save the calibration: {e} (it is used until you quit)"),
                    }
                    control.finish_calibration(Some(out.gain));
                    return;
                }
                Ok(out) => {
                    eprintln!("scrcpy-ios: calibration rejected, check moves were off by {:.0} %. Nothing was changed.", out.mean_error * 100.0);
                }
                Err(e) => eprintln!("scrcpy-ios: calibration failed: {e}"),
            }
            control.finish_calibration(None);
            if attempt >= 6 {
                eprintln!("scrcpy-ios: giving up on the calibration; run again with --calibrate when the iPhone shows a still screen");
                return;
            }
            attempt += 1;
            println!("scrcpy-ios: trying again in 10 seconds");
            thread::sleep(Duration::from_secs(10));
        }
    });
}

fn main() -> ExitCode {
    let cfg = match parse_args(env::args().skip(1)) {
        Ok(Parsed::Run(cfg)) => cfg,
        Ok(Parsed::Exit(code)) => return code,
        Err(msg) => {
            eprintln!("error: {msg}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let Some(uxplay) = find_uxplay() else {
        eprintln!("error: uxplay.exe not found next to scrcpy-ios.exe (expected ./uxplay/uxplay.exe)");
        return ExitCode::from(1);
    };

    set_console_title(&format!("scrcpy-ios - {}", cfg.name));

    // Started again by the watchdog: let the previous copy finish first.
    if let Some(pid) = env::var("SCRCPY_IOS_RESTART_AFTER").ok().and_then(|v| v.parse::<u32>().ok()) {
        watchdog::wait_for_exit(pid);
    }
    watchdog::warn_virtual_adapters();

    // Mouse control. Either a Bluetooth mouse (`_ble` is dropped, and stops advertising, on exit) or
    // WebDriverAgent (its processes are torn down when `_stack` drops).
    let mut _stack = None;
    let mut _ble = None;
    let mut touch_tx: Option<std::sync::mpsc::Sender<nav::NavEvent>> = None;
    let mut calibration: Option<(std::sync::Arc<ble::BleMouse>, std::sync::Arc<pointer::Control>)> = None;
    let gain_path = data_dir().join("pointer-gain.txt");
    if cfg.ble_mouse {
        match ble::BleMouse::start(cfg.keyboard.then_some(cfg.keyboard_country)) {
            Ok(mouse) => {
                let mouse = std::sync::Arc::new(mouse);
                let saved = gain::Gain::load(&gain_path);
                if saved.is_none() && !cfg.calibrate {
                    println!("scrcpy-ios: the pointer is not calibrated for your iPhone yet; clicks may land off target.");
                    println!("  Run once with --calibrate (after mirroring has started).");
                }
                let (tx, control) = pointer::spawn_worker(mouse.clone(), saved.unwrap_or_else(gain::Gain::builtin));
                touch_tx = Some(tx);
                calibration = Some((mouse.clone(), control));
                _ble = Some(mouse);
                println!("scrcpy-ios: Bluetooth mouse is advertising. On the iPhone: Settings -> Bluetooth ->");
                println!("  pick this PC (first time only), and turn on Settings -> Accessibility -> Touch -> AssistiveTouch.");
            }
            Err(e) => {
                eprintln!("error: Bluetooth mouse unavailable: {e}");
                return ExitCode::from(1);
            }
        }
    }
    if cfg.touch {
        let data = data_dir();
        let opts = tools::TouchOptions {
            ios_tool: cfg
                .ios_tool
                .clone()
                .unwrap_or_else(|| exe_dir().unwrap_or_default().join("tools").join("ios.exe")),
            bundle_id: cfg.wda_bundle.clone().unwrap_or_default(),
            data_dir: data.clone(),
        };
        if let Err(e) = std::fs::create_dir_all(&data) {
            eprintln!("error: cannot create {}: {e}", data.display());
            return ExitCode::from(1);
        }
        match tools::start(&opts) {
            Ok((stack, session, wda)) => {
                println!("scrcpy-ios: touch control ready");
                touch_tx = Some(touch::spawn_worker(wda, session, cfg.long_press_ms));
                _stack = Some(stack);
            }
            Err(e) => {
                eprintln!("error: touch control unavailable: {e}");
                return ExitCode::from(1);
            }
        }
    }

    println!("scrcpy-ios: waiting for iPhone as \"{}\" (Ctrl+C to quit)", cfg.name);
    println!("  iPhone: Control Center -> Screen Mirroring -> \"{}\"", cfg.name);
    println!("  Not listed? Allow this app in Windows Firewall (private network) and use the same Wi-Fi.");

    let mut cmd = build_command(&uxplay, &cfg);
    if touch_tx.is_some() {
        cmd.stdout(Stdio::piped());
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: failed to start {}: {e}", uxplay.display());
            return ExitCode::from(1);
        }
    };

    #[cfg(windows)]
    if cfg.keyboard {
        if let Some((mouse, control)) = &calibration {
            keys::start(child.id(), mouse.clone(), control.clone());
            println!("scrcpy-ios: keyboard forwarding is on while the mirror window has focus");
        }
    }
    let restart = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(windows)]
    if cfg.reannounce {
        let pid = child.id();
        watchdog::spawn_registration_watch(cfg.name.clone(), pid, restart.clone(), move || capture::find_window(pid).is_some());
    }
    #[cfg(windows)]
    if cfg.calibrate {
        if let Some((mouse, control)) = calibration.take() {
            spawn_calibration(child.id(), mouse, control, gain_path.clone());
        }
    }

    // With touch on, UxPlay's stdout carries the mouse events; everything else is passed through.
    let reader = touch_tx.take().zip(child.stdout.take()).map(|(tx, out)| {
        thread::spawn(move || {
            let mut out = BufReader::new(out);
            let mut buf = Vec::new();
            while matches!(out.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
                let line = String::from_utf8_lossy(&buf).trim_end().to_string();
                buf.clear();
                match nav::parse_line(&line) {
                    Some(ev) => {
                        let _ = tx.send(ev);
                    }
                    None if nav::is_nav_line(&line) => {}
                    None => println!("{line}"),
                }
            }
        })
    });

    let status = child.wait();
    drop(reader);
    if restart.load(std::sync::atomic::Ordering::SeqCst) {
        // the Bonjour registration was lost: start a fresh copy of this program, which registers again
        if let Ok(exe) = env::current_exe() {
            let spawned = Command::new(exe)
                .args(env::args().skip(1))
                .env("SCRCPY_IOS_RESTART_AFTER", std::process::id().to_string())
                .spawn();
            if let Err(e) = spawned {
                eprintln!("error: could not restart: {e}");
                return ExitCode::from(1);
            }
        }
        return ExitCode::SUCCESS;
    }
    match status {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => {
            eprintln!("error: uxplay exited with {status}");
            if cfg.sink == "d3d11videosink" && !cfg.software {
                eprintln!("hint: try --software, or --sink autovideosink if video output fails");
            }
            ExitCode::from(status.code().unwrap_or(1).clamp(1, 255) as u8)
        }
        Err(e) => {
            eprintln!("error: failed to wait for uxplay: {e}");
            ExitCode::from(1)
        }
    }
}
