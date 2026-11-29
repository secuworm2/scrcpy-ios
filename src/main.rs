//! scrcpy-ios: launcher that runs a bundled UxPlay (AirPlay receiver) with
//! low-latency defaults tuned for Windows (D3D11 hardware decode, no A/V sync),
//! and optionally forwards mouse input on the mirror window to the iPhone (WebDriverAgent).

mod ble;
mod calibrate;
mod doctor;
#[cfg(windows)]
mod capture;
mod gain;
mod keymap;
#[cfg(windows)]
mod keys;
mod nav;
mod paste;
mod pointer;
mod tools;
mod touch;
#[cfg(windows)]
mod tray;
mod watchdog;
mod wda;
#[cfg(windows)]
mod window;

use std::env;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;

const USAGE: &str = "\
scrcpy-ios - mirror an iPhone screen to this PC (AirPlay, via UxPlay)

USAGE:
    scrcpy-ios [OPTIONS] [-- <extra uxplay args>]

    Without options (e.g. started by double-click) the Bluetooth mouse and keyboard are on, the console is
    hidden and the program is controlled from its tray icon; the log goes to %LOCALAPPDATA%\\scrcpy-ios.

OPTIONS:
    -n, --name <NAME>     Name shown in the iPhone's Screen Mirroring list
                          (default: scrcpy-ios)
        --fps <N>         Maximum frame rate (default: 60)
        --software        Use software H.264 decoding (if hardware decode fails)
        --sync            Keep audio/video timestamp sync (adds latency)
        --sink <NAME>     GStreamer video sink (default: d3d11videosink)
        --decoder <NAME>  GStreamer H.264 decoder (default: d3d11h264dec)
        --debug           Print UxPlay debug output
        --no-tray         No tray icon
        --doctor          Check this PC for common problems (Bonjour, Wi-Fi, firewall, Bluetooth) and exit
        --no-fit          Keep UxPlay's window at the video size instead of fitting it to 90 % of the screen
                          height at the left edge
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
                              on-screen keyboard hides, and the Han/Eng key (sent as Caps Lock) or Caps Lock
                              switches between Korean and English (add a Korean keyboard on the iPhone).
                              Ctrl+V types the PC clipboard on the iPhone, Hangul included.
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
    tray: bool,
    doctor: bool,
    fit_window: bool,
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
        tray: true,
        doctor: false,
        fit_window: true,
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
            "--no-fit" => cfg.fit_window = false,
            "--no-tray" => cfg.tray = false,
            "--doctor" => cfg.doctor = true,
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

/// Started by double-click (this program owns its console window): hide the console and write the output to
/// `path` instead. Returns false, and changes nothing, when started from a console or with redirected output.
#[cfg(windows)]
fn hide_console_and_log_to(path: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Console::{
        GetConsoleMode, GetConsoleProcessList, GetConsoleWindow, GetStdHandle, SetStdHandle, CONSOLE_MODE,
        STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
    // SAFETY: plain console queries; the log file's handle is installed as stdout/stderr and deliberately kept
    // open (leaked) for the rest of the program.
    unsafe {
        let mut pids = [0u32; 4];
        if GetConsoleProcessList(&mut pids) != 1 {
            return false;
        }
        let Ok(out) = GetStdHandle(STD_OUTPUT_HANDLE) else { return false };
        let mut mode = CONSOLE_MODE::default();
        if GetConsoleMode(out, &mut mode).is_err() {
            return false;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(file) = std::fs::File::create(path) else { return false };
        let handle = HANDLE(file.as_raw_handle());
        if SetStdHandle(STD_OUTPUT_HANDLE, handle).is_err() || SetStdHandle(STD_ERROR_HANDLE, handle).is_err() {
            return false;
        }
        std::mem::forget(file);
        let _ = ShowWindow(GetConsoleWindow(), SW_HIDE);
        true
    }
}

#[cfg(windows)]
fn notify(text: &str) {
    tray::notify("scrcpy-ios", text);
}

#[cfg(windows)]
fn notify_warn(text: &str) {
    tray::warn("scrcpy-ios", text);
}

fn data_dir() -> PathBuf {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(exe_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("scrcpy-ios")
}

/// Set for a restarted copy when the output goes to the log file in the data directory.
#[cfg(windows)]
const ENV_LOGGING: &str = "SCRCPY_IOS_LOGGING";

static CALIBRATION_RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Waits for the mirror window, then measures the pointer gain and hands it to the pointer worker.
#[cfg(windows)]
fn spawn_calibration(
    pid: u32,
    mouse: std::sync::Arc<ble::BleMouse>,
    control: std::sync::Arc<pointer::Control>,
    path: PathBuf,
) {
    use std::sync::atomic::Ordering;
    if CALIBRATION_RUNNING.swap(true, Ordering::SeqCst) {
        notify("The pointer calibration is already running");
        return;
    }
    thread::spawn(move || {
        calibration(pid, mouse, control, path);
        CALIBRATION_RUNNING.store(false, Ordering::SeqCst);
    });
}

#[cfg(windows)]
fn calibration(pid: u32, mouse: std::sync::Arc<ble::BleMouse>, control: std::sync::Arc<pointer::Control>, path: PathBuf) {
    use std::time::Duration;
    {
        ble::init_thread();
        println!("scrcpy-ios: calibration starts once the iPhone is mirroring and connected over Bluetooth");
        if capture::find_window(pid).is_none() || !mouse.is_connected() {
            notify("The pointer calibration starts once the iPhone is mirroring and connected over Bluetooth");
        }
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
            notify("Calibrating the pointer, about a minute: show a still, light screen on the iPhone (the Settings list) and do not touch the mouse");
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
                    notify(&format!("Pointer calibration done (off by {:.1} % on average)", out.mean_error * 100.0));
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
                Err(e) => {
                    eprintln!("scrcpy-ios: calibration failed: {e}");
                    notify_warn(&format!("Pointer calibration failed: {e}"));
                }
            }
            control.finish_calibration(None);
            if attempt >= 6 {
                eprintln!("scrcpy-ios: giving up on the calibration; run again with --calibrate when the iPhone shows a still screen");
                notify_warn("Gave up on the pointer calibration; try again from the tray menu with a still screen on the iPhone");
                return;
            }
            attempt += 1;
            println!("scrcpy-ios: trying again in 10 seconds");
            thread::sleep(Duration::from_secs(10));
        }
    }
}

/// The tray icon and its menu.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn start_tray(
    cfg: &Config,
    pid: u32,
    control: Option<(std::sync::Arc<ble::BleMouse>, std::sync::Arc<pointer::Control>)>,
    keyboard: Option<keys::Keys>,
    uxplay: &Path,
    gain_path: &Path,
    log: Option<PathBuf>,
    restart: std::sync::Arc<std::sync::atomic::AtomicBool>,
    quitting: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    let title = if cfg.name == "scrcpy-ios" { cfg.name.clone() } else { format!("scrcpy-ios - {}", cfg.name) };

    let status = {
        let control = control.clone();
        move || tray::Status {
            bluetooth: control.as_ref().map(|(m, _)| m.is_connected()),
            mirroring: capture::find_window(pid).is_some(),
            calibrating: CALIBRATION_RUNNING.load(Ordering::SeqCst),
        }
    };
    let name = cfg.name.clone();
    let show_mirror: tray::Action = Arc::new(move || {
        use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SetForegroundWindow, ShowWindow, SW_RESTORE};
        if let Some(hwnd) = capture::find_window(pid) {
            // SAFETY: plain window management calls on UxPlay's top-level window.
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        } else {
            notify(&format!("Not mirroring yet. On the iPhone: Control Center -> Screen Mirroring -> \"{name}\""));
        }
    });
    let paste = keyboard.map(|k| Arc::new(move || k.paste_clipboard()) as tray::Action);
    let calibrate = control.map(|(mouse, control)| {
        let path = gain_path.to_path_buf();
        Arc::new(move || spawn_calibration(pid, mouse.clone(), control.clone(), path.clone())) as tray::Action
    });
    let check = {
        let (uxplay, gain) = (uxplay.to_path_buf(), gain_path.to_path_buf());
        Arc::new(move || {
            use windows::core::HSTRING;
            use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION, MB_OK};
            notify("Checking this PC, a few seconds...");
            let text = doctor::report(&doctor::run(&uxplay, &gain));
            println!("scrcpy-ios: check of this PC:\n{text}");
            // SAFETY: a modal message box owned by no window, on this worker thread.
            unsafe {
                MessageBoxW(None, &HSTRING::from(text), &HSTRING::from("scrcpy-ios - check this PC"), MB_OK | MB_ICONINFORMATION);
            }
        }) as tray::Action
    };
    let open_log = log.map(|path| {
        Arc::new(move || {
            let _ = Command::new("notepad").arg(&path).spawn();
        }) as tray::Action
    });
    let restart_action: tray::Action = Arc::new(move || {
        restart.store(true, Ordering::SeqCst);
        watchdog::kill_process(pid);
    });
    let quit: tray::Action = Arc::new(move || {
        quitting.store(true, Ordering::SeqCst);
        tray::remove();
        watchdog::kill_process(pid);
    });
    tray::start(
        title,
        status,
        tray::Actions {
            show_mirror: Some(show_mirror),
            paste,
            calibrate,
            check,
            open_log,
            restart: restart_action,
            quit,
        },
    );
}

fn main() -> ExitCode {
    // Started without options (double-click): Bluetooth mouse and keyboard on, controlled from the tray.
    let plain_start = env::args().len() <= 1;
    let mut cfg = match parse_args(env::args().skip(1)) {
        Ok(Parsed::Run(cfg)) => cfg,
        Ok(Parsed::Exit(code)) => return code,
        Err(msg) => {
            eprintln!("error: {msg}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    if plain_start {
        cfg.ble_mouse = true;
        cfg.keyboard = true;
    }
    let gain_path = data_dir().join("pointer-gain.txt");
    let Some(uxplay) = find_uxplay() else {
        eprintln!("error: uxplay.exe not found next to scrcpy-ios.exe (expected ./uxplay/uxplay.exe)");
        return ExitCode::from(1);
    };
    if cfg.doctor {
        print!("{}", doctor::report(&doctor::run(&uxplay, &gain_path)));
        return ExitCode::SUCCESS;
    }
    #[cfg(windows)]
    let log_path = data_dir().join("scrcpy-ios.log");
    // A copy started by a restart writes to the log it inherited from the previous one (its console is shared and
    // already hidden), so it cannot find out by itself: the previous copy tells it.
    #[cfg(windows)]
    let logging = cfg.tray && (hide_console_and_log_to(&log_path) || env::var_os(ENV_LOGGING).is_some());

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
    let mut calibrate_now = cfg.calibrate;
    if cfg.ble_mouse {
        match ble::BleMouse::start(cfg.keyboard.then_some(cfg.keyboard_country)) {
            Ok(mouse) => {
                let mouse = std::sync::Arc::new(mouse);
                let saved = gain::Gain::load(&gain_path);
                if saved.is_none() && plain_start {
                    // first run: measure the pointer as soon as the iPhone mirrors
                    calibrate_now = true;
                } else if saved.is_none() && !cfg.calibrate {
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
            Err(e) if plain_start => {
                eprintln!("scrcpy-ios: Bluetooth control is off: {e}");
                eprintln!("  Mirroring works without it; the mouse and keyboard cannot control the iPhone.");
                cfg.ble_mouse = false;
                cfg.keyboard = false;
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
    let mut keyboard = None;
    #[cfg(windows)]
    if cfg.keyboard {
        if let Some((mouse, control)) = &calibration {
            keyboard = keys::start(child.id(), mouse.clone(), control.clone());
            println!("scrcpy-ios: keyboard forwarding is on while the mirror window has focus (Ctrl+V pastes the PC clipboard)");
        }
    }
    #[cfg(windows)]
    {
        let title = if cfg.name == "scrcpy-ios" { cfg.name.clone() } else { format!("scrcpy-ios - {}", cfg.name) };
        window::spawn(child.id(), cfg.fit_window, title);
    }
    let restart = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(windows)]
    if cfg.reannounce {
        let pid = child.id();
        watchdog::spawn_registration_watch(cfg.name.clone(), pid, restart.clone(), move || capture::find_window(pid).is_some());
    }
    #[cfg(windows)]
    if calibrate_now {
        if let Some((mouse, control)) = calibration.clone() {
            spawn_calibration(child.id(), mouse, control, gain_path.clone());
        }
    }
    let quitting = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(windows)]
    if cfg.tray {
        start_tray(&cfg, child.id(), calibration.clone(), keyboard.clone(), &uxplay, &gain_path, logging.then_some(log_path.clone()), restart.clone(), quitting.clone());
    }

    // With touch on, UxPlay's stdout carries the mouse events; everything else is passed through.
    #[cfg(windows)]
    let uxplay_pid = child.id();
    let reader = touch_tx.take().zip(child.stdout.take()).map(|(tx, out)| {
        thread::spawn(move || {
            let mut out = BufReader::new(out);
            let mut buf = Vec::new();
            while matches!(out.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
                let line = String::from_utf8_lossy(&buf).trim_end().to_string();
                buf.clear();
                match nav::parse_line(&line) {
                    #[allow(unused_mut)]
                    Some(mut ev) => {
                        // The position UxPlay reports is only right while the window is exactly as large as the
                        // video, so it is taken from the cursor instead; the event says what happened and how
                        // large the video frame is.
                        #[cfg(windows)]
                        if let Some((x, y)) = ev.size.and_then(|frame| {
                            let (cursor, client) = capture::cursor_in_client(capture::find_window(uxplay_pid)?)?;
                            nav::video_point(cursor, client, (frame.0 as f64, frame.1 as f64))
                        }) {
                            (ev.x, ev.y) = (x, y);
                        }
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
    #[cfg(windows)]
    tray::remove();
    if quitting.load(std::sync::atomic::Ordering::SeqCst) {
        return ExitCode::SUCCESS;
    }
    if restart.load(std::sync::atomic::Ordering::SeqCst) {
        // the Bonjour registration was lost: start a fresh copy of this program, which registers again
        if let Ok(exe) = env::current_exe() {
            let mut cmd = Command::new(exe);
            cmd.args(env::args().skip(1)).env("SCRCPY_IOS_RESTART_AFTER", std::process::id().to_string());
            #[cfg(windows)]
            if logging {
                cmd.env(ENV_LOGGING, "1");
            }
            let spawned = cmd.spawn();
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
