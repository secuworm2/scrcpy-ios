//! Experiment: advertise this PC as a BLE HID (HOGP) mouse and, once an iPhone subscribes to the input
//! report, send relative mouse movements. Prints every GATT read/write/subscription so a failed pairing
//! can be diagnosed.
//!
//! Usage: ble-hid-probe [seconds_to_wait_for_a_subscriber (default 180)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::{Result, GUID};
use windows::Devices::Bluetooth::BluetoothAdapter;
use windows::Devices::Bluetooth::GenericAttributeProfile::*;
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataWriter, IBuffer};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

fn uuid16(v: u16) -> GUID {
    GUID::from_u128(((v as u128) << 96) | 0x0000_1000_8000_0080_5f9b_34fb)
}

fn buf(bytes: &[u8]) -> Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(bytes)?;
    w.DetachBuffer()
}

/// Relative mouse: 3 buttons, X, Y, wheel (report: buttons, dx, dy, wheel).
const REPORT_MAP: &[u8] = &[
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x09, 0x01, 0xA1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00,
    0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x05, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30,
    0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06, 0xC0, 0xC0,
];

fn now() -> String {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    format!("{:>5}.{:03}", d.as_secs() % 100_000, d.subsec_millis())
}

fn log(msg: &str) {
    println!("[{}] {msg}", now());
}

fn add_char(
    service: &GattLocalService,
    name: &str,
    uuid: u16,
    props: GattCharacteristicProperties,
    static_value: Option<&[u8]>,
    encrypted: bool,
) -> Result<GattLocalCharacteristic> {
    let p = GattLocalCharacteristicParameters::new()?;
    p.SetCharacteristicProperties(props)?;
    let level = if encrypted { GattProtectionLevel::EncryptionRequired } else { GattProtectionLevel::Plain };
    p.SetReadProtectionLevel(level)?;
    p.SetWriteProtectionLevel(level)?;
    if let Some(v) = static_value {
        p.SetStaticValue(&buf(v)?)?;
    }
    let r = service.CreateCharacteristicAsync(uuid16(uuid), &p)?.get()?;
    log(&format!("characteristic {name:<20} 0x{uuid:04X}: {:?}", r.Error()?));
    r.Characteristic()
}

fn main() -> Result<()> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let wait_secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(180);

    let adapter = BluetoothAdapter::GetDefaultAsync()?.get()?;
    log(&format!(
        "adapter: LE={} peripheral={} classic={}",
        adapter.IsLowEnergySupported()?,
        adapter.IsPeripheralRoleSupported()?,
        adapter.IsClassicSupported()?
    ));

    let res = GattServiceProvider::CreateAsync(uuid16(0x1812))?.get()?;
    log(&format!("HID service: {:?}", res.Error()?));
    let provider = res.ServiceProvider()?;
    let service = provider.Service()?;

    use GattCharacteristicProperties as P;
    let _info = add_char(&service, "HID Information", 0x2A4A, P::Read, Some(&[0x11, 0x01, 0x00, 0x02]), true)?;
    let _map = add_char(&service, "Report Map", 0x2A4B, P::Read, Some(REPORT_MAP), true)?;

    let control = add_char(&service, "HID Control Point", 0x2A4C, P::WriteWithoutResponse, None, true)?;
    control.WriteRequested(&TypedEventHandler::new(|_s: &Option<GattLocalCharacteristic>, a: &Option<GattWriteRequestedEventArgs>| {
        if let Some(a) = a {
            let d = a.GetDeferral()?;
            let r = a.GetRequestAsync()?.get()?;
            log(&format!("write HID Control Point ({} bytes)", r.Value()?.Length()?));
            d.Complete()?;
        }
        Ok(())
    }))?;

    let mode = add_char(&service, "Protocol Mode", 0x2A4E, P::Read | P::WriteWithoutResponse, None, true)?;
    mode.ReadRequested(&TypedEventHandler::new(|_s: &Option<GattLocalCharacteristic>, a: &Option<GattReadRequestedEventArgs>| {
        if let Some(a) = a {
            let d = a.GetDeferral()?;
            a.GetRequestAsync()?.get()?.RespondWithValue(&buf(&[0x01])?)?; // report protocol
            log("read Protocol Mode");
            d.Complete()?;
        }
        Ok(())
    }))?;

    let report = add_char(&service, "Report (input)", 0x2A4D, P::Read | P::Notify, None, true)?;
    report.ReadRequested(&TypedEventHandler::new(|_s: &Option<GattLocalCharacteristic>, a: &Option<GattReadRequestedEventArgs>| {
        if let Some(a) = a {
            let d = a.GetDeferral()?;
            a.GetRequestAsync()?.get()?.RespondWithValue(&buf(&[0, 0, 0, 0])?)?;
            log("read Report");
            d.Complete()?;
        }
        Ok(())
    }))?;
    let dp = GattLocalDescriptorParameters::new()?;
    dp.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
    dp.SetStaticValue(&buf(&[0x00, 0x01])?)?; // report id 0, input report
    let d = report.CreateDescriptorAsync(uuid16(0x2908), &dp)?.get()?;
    log(&format!("descriptor Report Reference 0x2908: {:?}", d.Error()?));

    let subscribers = Arc::new(AtomicUsize::new(0));
    {
        let subscribers = subscribers.clone();
        report.SubscribedClientsChanged(&TypedEventHandler::new(move |s: &Option<GattLocalCharacteristic>, _| {
            if let Some(s) = s {
                let n = s.SubscribedClients()?.Size()? as usize;
                subscribers.store(n, Ordering::SeqCst);
                log(&format!("subscribed clients: {n}"));
            }
            Ok(())
        }))?;
    }
    provider.AdvertisementStatusChanged(&TypedEventHandler::new(|s: &Option<GattServiceProvider>, _| {
        if let Some(s) = s {
            log(&format!("advertisement status: {:?}", s.AdvertisementStatus()?));
        }
        Ok(())
    }))?;

    let ap = GattServiceProviderAdvertisingParameters::new()?;
    ap.SetIsConnectable(true)?;
    ap.SetIsDiscoverable(true)?;
    provider.StartAdvertisingWithParameters(&ap)?;
    log(&format!(
        "ADVERTISING as a BLE HID mouse. On the iPhone: Settings > Bluetooth, pick this PC. Waiting up to {wait_secs}s for a subscriber..."
    ));

    let deadline = Instant::now() + Duration::from_secs(wait_secs);
    while subscribers.load(Ordering::SeqCst) == 0 {
        if Instant::now() > deadline {
            log("no subscriber within the time limit; stopping");
            provider.StopAdvertising()?;
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }

    log("subscriber connected");
    let timings = Arc::new(Mutex::new(Vec::<u128>::new()));
    let send = |buttons: u8, dx: i8, dy: i8, wheel: i8| -> Result<()> {
        let t = Instant::now();
        report.NotifyValueAsync(&buf(&[buttons, dx as u8, dy as u8, wheel as u8])?)?.get()?;
        timings.lock().unwrap().push(t.elapsed().as_micros());
        Ok(())
    };

    if std::env::args().any(|a| a == "--pattern") {
        log("moving the pointer in a square in 3 s (watch the iPhone)...");
        thread::sleep(Duration::from_secs(3));
        for (dx, dy) in [(4i8, 0i8), (0, 4), (-4, 0), (0, -4)] {
            for _ in 0..60 {
                send(0, dx, dy, 0)?;
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    // Local control on UDP 127.0.0.1:47800 for measurements. Commands (one per datagram):
    //   move <dx> <dy> [interval_ms]   relative move split into <=127-unit reports (default 8 ms apart)
    //   rep <dx> <dy> <count> <gap_ms> <count> reports of (dx,dy), <gap_ms> apart
    //   btn <mask>                     set button state (1 left, 2 right, 4 middle) and send a report
    //   wheel <n>                      one wheel report
    //   stats | quit
    let sock = std::net::UdpSocket::bind("127.0.0.1:47800").map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
    sock.set_read_timeout(Some(Duration::from_millis(500))).ok();
    log("control: UDP 127.0.0.1:47800 (move/btn/wheel/stats/quit); idle timeout 600 s");
    let mut buttons = 0u8;
    let mut idle = Instant::now();
    let mut data = [0u8; 256];
    while idle.elapsed() < Duration::from_secs(600) {
        let Ok((n, _)) = sock.recv_from(&mut data) else { continue };
        idle = Instant::now();
        let line = String::from_utf8_lossy(&data[..n]).trim().to_string();
        let mut it = line.split_whitespace();
        match it.next() {
            Some("move") => {
                let dx: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let dy: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let gap: u64 = it.next().and_then(|v| v.parse().ok()).unwrap_or(8);
                let (mut rx, mut ry) = (dx, dy);
                while rx != 0 || ry != 0 {
                    let sx = rx.clamp(-127, 127);
                    let sy = ry.clamp(-127, 127);
                    send(buttons, sx as i8, sy as i8, 0)?;
                    rx -= sx;
                    ry -= sy;
                    thread::sleep(Duration::from_millis(gap));
                }
                log(&format!("moved {dx},{dy}"));
            }
            Some("rep") => {
                // rep <dx> <dy> <count> <gap_ms>: <count> reports of (dx,dy) each, <gap_ms> apart
                let dx: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let dy: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let count: u32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(1);
                let gap: u64 = it.next().and_then(|v| v.parse().ok()).unwrap_or(8);
                for _ in 0..count {
                    send(buttons, dx.clamp(-127, 127) as i8, dy.clamp(-127, 127) as i8, 0)?;
                    thread::sleep(Duration::from_millis(gap));
                }
                log(&format!("rep {dx},{dy} x{count} gap {gap}ms"));
            }
            Some("btn") => {
                buttons = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                send(buttons, 0, 0, 0)?;
                log(&format!("buttons={buttons}"));
            }
            Some("wheel") => {
                let w: i32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                send(buttons, 0, 0, w.clamp(-127, 127) as i8)?;
                log(&format!("wheel {w}"));
            }
            Some("stats") => {
                let t = timings.lock().unwrap();
                let avg = t.iter().sum::<u128>() / t.len().max(1) as u128;
                let max = t.iter().copied().max().unwrap_or(0);
                log(&format!("sent {} reports; NotifyValueAsync avg {avg} us, max {max} us", t.len()));
            }
            Some("quit") => break,
            _ => log(&format!("unknown command: {line}")),
        }
    }
    log("stopping");
    send(0, 0, 0, 0).ok();
    provider.StopAdvertising()?;
    Ok(())
}
