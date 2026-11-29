# scrcpy-ios

Mirror an iPhone to a Windows PC and control it with the PC's mouse and keyboard, in the spirit of
[scrcpy](https://github.com/Genymobile/scrcpy). No drivers, no jailbreak, nothing to install on the iPhone.

- **Mirroring** over AirPlay on the same Wi-Fi, using a bundled [UxPlay](https://github.com/FDH2/UxPlay) tuned for
  low latency (hardware H.264 decoding with Direct3D 11, no audio/video sync).
- **Control** over Bluetooth: the PC presents itself to the iPhone as a Bluetooth mouse and keyboard. Clicks, real
  drags, long presses and scrolling on the mirror window are passed to the iPhone's AssistiveTouch pointer.
- **Typing** with the PC keyboard, including Korean, and pasting the PC clipboard onto the iPhone.

Tested on iPhone 8 (iOS 15.6) and iPhone X (iOS 16.7) with Windows 10. Landscape, Dynamic Island models, iPad and
iOS 17+ have not been tested yet.

## Contents

- [Quick start](#quick-start)
- [Mouse and keyboard control](#mouse-and-keyboard-control)
- [Command-line options](#command-line-options)
- [Touch control with WebDriverAgent (optional)](#touch-control-with-webdriveragent-optional)
- [Troubleshooting](#troubleshooting)
- [Building](#building)
- [License](#license)

## Quick start

Requirements: Windows 10/11 x64, Apple Bonjour (comes with iTunes or "Bonjour Print Services for Windows"), and for
control a Bluetooth adapter that supports the Bluetooth LE peripheral role.

1. Download `scrcpy-ios-<version>-windows-x64.zip` from [Releases](https://github.com/secuworm2/scrcpy-ios/releases)
   and unzip it anywhere. Keep the folder together: `scrcpy-ios.exe` runs the `uxplay` folder next to it.
2. Connect the PC and the iPhone to the **same Wi-Fi** (not a guest network or one with client isolation).
3. Run `scrcpy-ios.exe`. The file is not code-signed, so Windows SmartScreen may warn the first time: choose
   **More info → Run anyway**. If Windows Firewall asks, allow it on **private networks**.
4. On the iPhone, open **Control Center → Screen Mirroring** and choose **scrcpy-ios**.
5. Keep the iPhone screen on while mirroring (Settings → Display & Brightness → Auto-Lock → Never, or a long time).

Started without options, the program runs from a **tray icon** with no console window, and Bluetooth mouse and
keyboard control are on.

| Tray icon dot | Meaning |
|---|---|
| Gray | waiting for the iPhone over Bluetooth |
| Orange | connected over Bluetooth |
| Green | mirroring |
| Blue | calibrating the pointer |

- Left-click the icon to bring the mirror window to the front.
- Right-click for the menu: paste the PC clipboard, calibrate the pointer, check this PC, open the log, restart, quit.
- The log is written to `%LOCALAPPDATA%\scrcpy-ios\scrcpy-ios.log`.
- The mirror window opens at 90 % of the screen height on the left edge. Alt+Enter toggles full screen.

## Mouse and keyboard control

The PC appears to the iPhone as a Bluetooth mouse and a Bluetooth keyboard. Mouse movement over the mirror window
drives the AssistiveTouch pointer; nothing needs to be signed or installed on the iPhone.

| On the mirror window | On the iPhone |
|---|---|
| Click | tap |
| Press and drag | drag, live |
| Press and hold | long press |
| Wheel | scroll |
| Right click, middle click | pointer buttons 2 and 3 (assign Home, App Switcher, ... in AssistiveTouch) |

### One-time setup

1. Run `scrcpy-ios.exe` (or `scrcpy-ios.exe --ble-mouse --keyboard`).
2. On the iPhone, open Settings → Bluetooth and pair with this PC (`WIN-...`). If two `WIN-...` entries are listed,
   pick the **second** one (Bluetooth LE). Afterwards the iPhone reconnects by itself within about a second.
3. Turn on Settings → Accessibility → Touch → **AssistiveTouch**.
4. Calibrate the pointer (see below). The first run does this automatically once mirroring and Bluetooth are both
   connected.
5. Optional: in AssistiveTouch → Devices → this PC → Customize Additional Buttons, assign actions such as Home or
   App Switcher to button 2 (right click) and button 3 (middle click).

### Calibrating the pointer

The Bluetooth mouse moves the pointer relatively, so the program has to know how far the pointer travels per
report. Calibration measures this from the mirror window in about a minute and saves it to
`%LOCALAPPDATA%\scrcpy-ios\pointer-gain.txt`. Run it again from the tray menu (**Calibrate pointer**) or with
`--ble-mouse --calibrate`.

- Show a **light, still screen** on the iPhone, such as the Settings list. The pointer must be visible.
- Do not touch the iPhone or the mouse, and do not minimize or resize the mirror window. Other windows may cover it.
- Calibrate again after changing the AssistiveTouch **Tracking Speed** slider, or clicks land centimeters off.
- One calibration is kept. iPhones with the same screen width (iPhone 8 and iPhone X) measured within 1-2 % of each
  other, but recalibrating after switching models is safer.

### Keyboard

While the mirror window has focus, keys go to the iPhone, which treats them like any Bluetooth keyboard: the on-screen
keyboard hides and the iPhone's own layout applies.

- **Korean / English**: the Han/Eng key (sent as a short Caps Lock) or Caps Lock switches the input language. Add a
  Korean keyboard on the iPhone and turn on Settings → General → Keyboard → Hardware Keyboard → *Caps Lock to switch
  to/from Latin*.
- **Windows shortcuts stay with Windows**: Alt+Tab, Alt+F4, Alt+Enter, Ctrl+Esc and the Windows key.
- **Ctrl+V** (or the tray menu) types the PC clipboard on the iPhone. Hangul is typed as two-set (dubeolsik) keys and
  the iPhone composes it again; the input language is switched as needed. Emoji and other scripts are skipped.
  Press any key in the mirror window to stop a long paste.
- The iPhone does not report its input language, so the program tracks it from the keys it sends. Right after
  start it assumes the iPhone is in the language the pasted text starts with. If a paste comes out in the wrong
  language (`dkssud` instead of `안녕`), press **Ctrl+Space** once (the program forgets its guess), switch the
  iPhone to the language the text starts with, and paste again.
- To tap the on-screen keyboard with the mouse instead, turn on AssistiveTouch → *Show Onscreen Keyboard*.

### Several iPhones

Several iPhones can be paired, but input goes to the iPhone currently connected over Bluetooth. Turn Bluetooth off on
the iPhone you stop using. An iPhone that stops answering is detected within a second and skipped.

### Limitations

- Most of the latency (about 200 ms) is the AirPlay video path. The Bluetooth input path adds only a few
  milliseconds, and a higher tracking speed does not reduce it.
- The AssistiveTouch pointer and menu button are visible on the iPhone and in the mirror.
- Calibration assumes the pointer moves the same distance vertically as horizontally.
- The PC's Bluetooth adapter must support the LE peripheral role (`--doctor` checks it).

## Command-line options

Run `scrcpy-ios.exe --help` for the full list. With any option given, Bluetooth control is only on with
`--ble-mouse` (and `--keyboard`), and when started from a console the output goes to that console. The tray icon is
still shown unless `--no-tray` is given.

| Option | Description |
|---|---|
| `-n, --name <NAME>` | Name shown in the iPhone's Screen Mirroring list (default `scrcpy-ios`) |
| `--fps <N>` | Maximum frame rate (default 60) |
| `--software` | Software H.264 decoding, if hardware decoding fails |
| `--sync` | Keep audio/video sync (adds latency) |
| `--ble-mouse` | Control the iPhone as a Bluetooth mouse |
| `--keyboard` | With `--ble-mouse`: also forward the keyboard and Ctrl+V paste |
| `--calibrate` | With `--ble-mouse`: measure and save the pointer gain |
| `--doctor` | Check this PC for common problems and exit |
| `--no-tray` | No tray icon |
| `--no-fit` | Keep UxPlay's window size instead of fitting it to the screen |
| `--no-reannounce` | Do not restart when this PC drops out of the iPhone's list |
| `--touch`, `--wda-bundle <ID>` | Touch control through WebDriverAgent (see below) |
| `-- <args>` | Pass the remaining arguments to UxPlay |

## Touch control with WebDriverAgent (optional)

An alternative to Bluetooth control that needs [WebDriverAgent](https://github.com/appium/WebDriverAgent) (WDA)
signed and installed on the iPhone, and a USB connection. Click is a tap, drag is a swipe, press-and-hold is a long
press.

**Setup**

1. Download `WebDriverAgentRunner-Runner.zip` from the
   [WebDriverAgent releases](https://github.com/appium/WebDriverAgent/releases), put the app in a `Payload/` folder
   and zip it as an `.ipa`. **Delete the `*.dSYM` folders** first, or Sideloadly fails to sign it.
2. Sign and install it with [Sideloadly](https://sideloadly.io) using an Apple ID (a free one works), then trust the
   developer under Settings → General → VPN & Device Management.
3. Note the installed bundle ID, which looks like `com.facebook.WebDriverAgentRunner.xctrunner.<TeamID>`.

**Run**

```
scrcpy-ios.exe --touch --wda-bundle com.facebook.WebDriverAgentRunner.xctrunner.<TeamID>
```

The bundle ID can also be given in the `SCRCPY_IOS_WDA_BUNDLE` environment variable. This mode needs
`tools\ios.exe` from [go-ios](https://github.com/danielpaulus/go-ios) (MIT, fetched by `scripts\fetch-go-ios.ps1`),
which mounts the developer disk image, starts WDA and forwards its port automatically.

**Limitations**

- WDA signed with a free Apple ID expires after 7 days and must be signed again.
- Each tap takes about 130-160 ms (WDA synthesizes the event).
- WDA only accepts a whole press-move-release gesture, so a drag reaches the iPhone after the mouse is released.
  Long presses are sent after 0.45 s and held for `--long-press-ms` (default 1000). Slow drags such as sliders or
  moving icons do not work well.
- iOS 17+ uses a different tunnel and is not supported yet (tested on iOS 15.6).

## Troubleshooting

Start with **`scrcpy-ios.exe --doctor`** (or **Check this PC** in the tray menu). It checks Bonjour, Wi-Fi packet
coalescing, virtual network adapters, the network profile, firewall rules and Bluetooth.

**The PC is not in the iPhone's Screen Mirroring list**
- Allow the app in Windows Firewall on private networks, make sure both devices are on the same Wi-Fi, and check
  for client isolation on the router or blocking by antivirus software.
- Intel Wi-Fi adapters: turn off **Packet Coalescing** (Device Manager → the Wi-Fi adapter → Advanced). With it on,
  the iPhone's discovery (mDNS) queries may never reach the PC. As administrator:
  `Set-NetAdapterAdvancedProperty -Name 'Wi-Fi' -RegistryKeyword '*PacketCoalescing' -RegistryValue 0`
- If the PC drops out of the list later (Wi-Fi change, Bonjour restart), the program notices within about a minute
  and restarts itself. This needs `dns-sd.exe`, which comes with Bonjour.

**Listed, but the iPhone says it cannot connect**
- Virtual network adapters (VMware, VirtualBox, Hyper-V) can make UxPlay advertise an address the iPhone cannot
  reach. Disable them and start again; the program prints a hint when it finds one.

**Mouse or keyboard does nothing after pairing**
- If the log keeps showing `sending over Bluetooth timed out`, remove the pairing on both sides (iPhone: Bluetooth
  settings; PC: Settings → Bluetooth devices), restart the program and pair again with the second `WIN-...` entry.
- iOS remembers a device's services. After switching between a mouse-only and a mouse-and-keyboard setup, or after
  updating from an older version, forget `WIN-...` on the iPhone (both entries), toggle Bluetooth, and pair again.
  This also fixes the wheel not scrolling on iOS 16.

**Other**
- No window, or the program exits right away: run `scrcpy-ios.exe --software --debug` to see UxPlay's output.
- The video freezes: make sure the iPhone screen did not turn off or lock.

## Building

Requirements: Windows 10/11 x64, [Rust](https://rustup.rs) with the MSVC build tools, and
[MSYS2](https://www.msys2.org) installed in `C:\msys64`.

```sh
# 1. In an MSYS2 UCRT64 shell, install UxPlay's dependencies
pacman -S --needed git make diffutils mingw-w64-ucrt-x86_64-{gcc,cmake,ninja,nasm,openssl,libplist,gstreamer,gst-plugins-base,gst-plugins-good,gst-plugins-bad,gst-libav}

# 2. Fetch UxPlay at a pinned commit, apply patches/ and build it
bash scripts/setup-uxplay.sh

# 3. Build a minimal LGPL FFmpeg (AAC-ELD and ALAC decoders only; the source is downloaded)
bash scripts/build-ffmpeg-min.sh

# 4. In PowerShell: build the launcher and assemble the bundle in dist/scrcpy-ios/
powershell -File scripts/package.ps1
```

`cargo test` runs the unit tests (pointer planning, calibration against a simulated iPhone, key mapping, Hangul
paste, the PC check).

### Project layout

| Path | Contents |
|---|---|
| `src/main.rs` | Launcher: runs UxPlay and wires everything together |
| `src/ble.rs` | Bluetooth LE HID mouse and keyboard (two HID services) |
| `src/pointer.rs`, `src/gain.rs`, `src/calibrate.rs`, `src/capture.rs` | Pointer positioning by dead reckoning, gain table, automatic calibration, mirror window capture |
| `src/keys.rs`, `src/keymap.rs`, `src/paste.rs` | Keyboard hook, HID key mapping, clipboard paste with Hangul decomposition |
| `src/tray.rs`, `src/doctor.rs`, `src/window.rs`, `src/watchdog.rs` | Tray icon, PC check, window fitting, Bonjour watch |
| `src/touch.rs`, `src/wda.rs`, `src/tools.rs` | WebDriverAgent touch control |
| `patches/` | Patches applied to UxPlay (mouse events from the video window, AAC decoder fallback) |
| `docs/` | Notes on input methods and measurements, and the USB (QuickTime) experiment |

Why two HID services: when the mouse and keyboard share one HID device, one of them becomes a secondary usage, and
iOS rejects each case differently. With the mouse first, iOS 15 does not register the keyboard as a hardware keyboard
(the on-screen keyboard stays and Hangul cannot be typed); with the keyboard first, iOS 16's AssistiveTouch does not
scroll with the wheel. See `docs/touch-input-notes.md` for the measurements behind the pointer model.

## License

Copyright (C) 2026 SECUWORM

scrcpy-ios is free software: you can redistribute it and/or modify it under the terms of the GNU General Public
License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any
later version (GPL-3.0-or-later, see `LICENSE`), the same license family as UxPlay. It comes with no warranty.

- Versions and licenses of the bundled third-party components (UxPlay, FFmpeg, GStreamer, ...) are listed in
  `THIRD_PARTY_LICENSES.txt` in the bundle, with full texts in `licenses\`.
- FFmpeg is a minimal LGPL build made by `scripts/build-ffmpeg-min.sh` and can be replaced with ABI-compatible
  FFmpeg 9.0.x DLLs.
- UxPlay is used with the changes in `patches/`; the pinned upstream commit is in `scripts/setup-uxplay.sh`.

AirPlay support comes from [UxPlay](https://github.com/FDH2/UxPlay) and the projects it builds on (RPiPlay,
shairplay).
