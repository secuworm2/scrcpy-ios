//! Starts everything touch control needs on the PC side with go-ios (`ios.exe`):
//! mounts the developer disk image, runs the sideloaded WebDriverAgent on the iPhone and forwards its
//! port over USB. Child processes are killed when the returned `TouchStack` is dropped.

use crate::wda::Wda;
use std::fs::{self, File};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub const WDA_PORT: u16 = 8100;
const READY_TIMEOUT: Duration = Duration::from_secs(45);

pub struct TouchOptions {
    pub ios_tool: PathBuf,
    pub bundle_id: String,
    pub data_dir: PathBuf,
}

pub struct TouchStack {
    children: Vec<Child>,
}

impl Drop for TouchStack {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn command(tool: &PathBuf) -> Command {
    let mut cmd = Command::new(tool);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Returns the running stack, a fresh WDA session id and the WDA client.
pub fn start(opts: &TouchOptions) -> Result<(TouchStack, String, Wda), String> {
    if !opts.ios_tool.is_file() {
        return Err(format!("go-ios not found: {} (use --ios-tool)", opts.ios_tool.display()));
    }
    let devimages = opts.data_dir.join("devimages");
    fs::create_dir_all(&devimages).map_err(|e| format!("cannot create {}: {e}", devimages.display()))?;

    println!("scrcpy-ios: mounting developer disk image (first time downloads it)...");
    match command(&opts.ios_tool).arg("image").arg("auto").arg(format!("--basedir={}", devimages.display())).output() {
        Ok(out) if out.status.success() => {}
        Ok(out) => eprintln!(
            "scrcpy-ios: warning: image mount reported an error (continuing, it may already be mounted): {}",
            String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")
        ),
        Err(e) => return Err(format!("cannot run {}: {e}", opts.ios_tool.display())),
    }

    let log_path = opts.data_dir.join("wda.log");
    let log = File::create(&log_path).map_err(|e| format!("cannot create {}: {e}", log_path.display()))?;
    let log_err = log.try_clone().map_err(|e| e.to_string())?;

    println!("scrcpy-ios: starting WebDriverAgent on the iPhone...");
    let runwda = command(&opts.ios_tool)
        .arg("runwda")
        .arg(format!("--bundleid={}", opts.bundle_id))
        .arg(format!("--testrunnerbundleid={}", opts.bundle_id))
        .arg("--xctestconfig=WebDriverAgentRunner.xctest")
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .spawn()
        .map_err(|e| format!("cannot start runwda: {e}"))?;
    let mut stack = TouchStack { children: vec![runwda] };

    let forward = command(&opts.ios_tool)
        .arg("forward")
        .arg(WDA_PORT.to_string())
        .arg("8100")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start port forward: {e}"))?;
    stack.children.push(forward);

    let wda = Wda::new(WDA_PORT);
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        if wda.is_ready() {
            break;
        }
        if let Ok(Some(status)) = stack.children[0].try_wait() {
            return Err(format!(
                "WebDriverAgent exited ({status}). Is the WDA app installed/trusted and the iPhone unlocked? See {}",
                log_path.display()
            ));
        }
        if Instant::now() > deadline {
            return Err(format!("WebDriverAgent did not become ready in {}s. See {}", READY_TIMEOUT.as_secs(), log_path.display()));
        }
        thread::sleep(Duration::from_millis(500));
    }

    let session = wda.create_session()?;
    wda.apply_fast_settings(&session);
    Ok((stack, session, wda))
}
