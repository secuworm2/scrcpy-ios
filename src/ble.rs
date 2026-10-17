//! BLE HID (HID-over-GATT) mouse: makes this PC look like a Bluetooth mouse to the iPhone.
//!
//! With AssistiveTouch on, iOS treats it as a pointing device, which gives real press / drag / hold
//! (WebDriverAgent can only replay whole gestures). The report is relative: [buttons, dx, dy, wheel].
//! Verified on iOS 15.6 with Windows 10 (see docs/touch-input-notes.md): Windows lets an app create the HID
//! service, the iPhone pairs once and reconnects by itself afterwards.
//!
//! With `keyboard` on, a standard keyboard is added to the same HID service (report IDs 1 = mouse, 2 = keyboard).
//! iOS caches a device's report map, so the first time this is switched the iPhone has to forget the PC and pair again.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::{Result, GUID};
use windows::Devices::Bluetooth::BluetoothAdapter;
use windows::Devices::Bluetooth::GenericAttributeProfile::*;
use windows::Foundation::{AsyncStatus, IAsyncOperation, TypedEventHandler};
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

/// Bluetooth SIG 16-bit UUID in the base UUID.
fn uuid16(v: u16) -> GUID {
    GUID::from_u128(((v as u128) << 96) | 0x0000_1000_8000_0080_5f9b_34fb)
}

/// Waits for a notification to be delivered, but not forever: a stalled link must not hang the caller.
fn wait_delivered<T: windows::core::RuntimeType + 'static>(op: IAsyncOperation<T>) -> std::result::Result<(), String> {
    let start = Instant::now();
    loop {
        match op.Status().map_err(|e| e.message())? {
            AsyncStatus::Started => {
                if start.elapsed() > Duration::from_secs(3) {
                    let _ = op.Cancel();
                    return Err("sending over Bluetooth timed out (is the iPhone still connected?)".into());
                }
                if start.elapsed() < Duration::from_millis(20) {
                    thread::yield_now();
                } else {
                    thread::sleep(Duration::from_millis(1));
                }
            }
            AsyncStatus::Completed => return op.GetResults().map(|_| ()).map_err(|e| e.message()),
            _ => return Err("sending over Bluetooth failed".into()),
        }
    }
}

fn buf(bytes: &[u8]) -> Result<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(bytes)?;
    w.DetachBuffer()
}

/// Relative mouse: 3 buttons, X, Y, wheel. Input report = [buttons, dx, dy, wheel] (no report ID).
const REPORT_MAP: &[u8] = &[
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x09, 0x01, 0xA1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00,
    0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x05, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30,
    0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06, 0xC0, 0xC0,
];

/// A keyboard (report ID 2: modifiers, reserved, 6 keys; LED output report) plus the mouse (report ID 1).
/// The keyboard must come first: iOS (backboardd) ignores a keyboard that is only the device's secondary usage
/// ("Ignoring service with secondary keyboard usage"). Keys still arrive then, but the iPhone does not treat it as
/// a hardware keyboard: the on-screen keyboard stays up and switching the input language does not change how keys
/// are translated (Hangul could not be typed).
const REPORT_MAP_COMBO: &[u8] = &[
    // keyboard
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x85, 0x02, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75,
    0x01, 0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05, 0x75, 0x01, 0x05, 0x08, 0x19, 0x01,
    0x29, 0x05, 0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91, 0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05,
    0x07, 0x19, 0x00, 0x29, 0x65, 0x81, 0x00, 0xC0,
    // mouse
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x85, 0x01, 0x09, 0x01, 0xA1, 0x00, 0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15,
    0x00, 0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x05, 0x81, 0x03, 0x05, 0x01, 0x09, 0x30,
    0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06, 0xC0, 0xC0,
];

pub const BUTTON_LEFT: u8 = 1;

/// WinRT needs the calling thread to be initialized; call this at the start of every thread that uses `BleMouse`.
pub fn init_thread() {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).ok() };
}

pub struct BleMouse {
    report: GattLocalCharacteristic,
    /// Keyboard input report, when the keyboard is enabled.
    kbd: Option<GattLocalCharacteristic>,
    provider: GattServiceProvider,
    subscribers: Arc<AtomicUsize>,
    /// Keyboard LEDs as the iPhone last set them (bit 0 Num Lock, bit 1 Caps Lock, ...), `LEDS_KNOWN` once it has.
    leds: Arc<AtomicU16>,
    stop: Arc<AtomicBool>,
    /// Serializes notifications so reports from different threads keep their order.
    send_lock: Mutex<()>,
    watchdog: Option<JoinHandle<()>>,
}

fn add_char(
    service: &GattLocalService,
    uuid: u16,
    props: GattCharacteristicProperties,
    static_value: Option<&[u8]>,
) -> Result<GattLocalCharacteristic> {
    let p = GattLocalCharacteristicParameters::new()?;
    p.SetCharacteristicProperties(props)?;
    // Encryption is required: that makes the iPhone start pairing/bonding.
    p.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
    p.SetWriteProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
    if let Some(v) = static_value {
        p.SetStaticValue(&buf(v)?)?;
    }
    let r = service.CreateCharacteristicAsync(uuid16(uuid), &p)?.get()?;
    if r.Error()? != windows::Devices::Bluetooth::BluetoothError::Success {
        return Err(windows::core::Error::new(
            windows::core::HRESULT(-1),
            format!("creating GATT characteristic 0x{uuid:04X} failed: {:?}", r.Error()?),
        ));
    }
    r.Characteristic()
}

const LEDS_KNOWN: u16 = 0x100;

/// Whether this PC's Bluetooth can show up as a mouse / keyboard: it needs Bluetooth LE and the peripheral role.
pub fn adapter_check() -> std::result::Result<(), String> {
    init_thread();
    let adapter = BluetoothAdapter::GetDefaultAsync()
        .and_then(|op| op.get())
        .map_err(|_| "no Bluetooth adapter found (or Bluetooth is turned off)".to_string())?;
    if !adapter.IsLowEnergySupported().unwrap_or(false) {
        return Err("the Bluetooth adapter does not support Bluetooth LE".into());
    }
    if !adapter.IsPeripheralRoleSupported().unwrap_or(false) {
        return Err("the Bluetooth adapter cannot act as a BLE peripheral (needed to appear as a mouse)".into());
    }
    Ok(())
}

fn start_advertising(provider: &GattServiceProvider) -> Result<()> {
    let ap = GattServiceProviderAdvertisingParameters::new()?;
    ap.SetIsConnectable(true)?;
    ap.SetIsDiscoverable(true)?;
    provider.StartAdvertisingWithParameters(&ap)
}

fn is_advertising(provider: &GattServiceProvider) -> bool {
    matches!(
        provider.AdvertisementStatus(),
        Ok(GattServiceProviderAdvertisementStatus::Started) | Ok(GattServiceProviderAdvertisementStatus::StartedWithoutAllAdvertisementData)
    )
}

impl BleMouse {
    /// `keyboard`: `Some(country code)` adds a keyboard that reports that HID country code (0 = not localized).
    pub fn start(keyboard: Option<u8>) -> std::result::Result<Self, String> {
        Self::start_inner(keyboard).map_err(|e| e.message())
    }

    fn start_inner(keyboard_country: Option<u8>) -> Result<Self> {
        let keyboard = keyboard_country.is_some();
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).ok() };
        let adapter = BluetoothAdapter::GetDefaultAsync()?.get()?;
        if !adapter.IsLowEnergySupported()? || !adapter.IsPeripheralRoleSupported()? {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(-1),
                "this PC's Bluetooth adapter cannot act as a BLE peripheral (needed to appear as a mouse)",
            ));
        }

        let created = GattServiceProvider::CreateAsync(uuid16(0x1812))?.get()?;
        if created.Error()? != windows::Devices::Bluetooth::BluetoothError::Success {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(-1),
                format!("Windows refused to create the HID service: {:?}", created.Error()?),
            ));
        }
        let provider = created.ServiceProvider()?;
        let service = provider.Service()?;

        use GattCharacteristicProperties as P;
        // HID Information: bcdHID 1.11, country code, flags (normally connectable).
        let country = keyboard_country.unwrap_or(0x00);
        add_char(&service, 0x2A4A, P::Read, Some(&[0x11, 0x01, country, 0x02]))?;
        add_char(&service, 0x2A4B, P::Read, Some(if keyboard { REPORT_MAP_COMBO } else { REPORT_MAP }))?; // Report Map
        add_char(&service, 0x2A4C, P::WriteWithoutResponse, None)?; // HID Control Point
        let mode = add_char(&service, 0x2A4E, P::Read | P::WriteWithoutResponse, None)?; // Protocol Mode
        mode.ReadRequested(&TypedEventHandler::new(|_s: &Option<GattLocalCharacteristic>, a: &Option<GattReadRequestedEventArgs>| {
            if let Some(a) = a {
                let d = a.GetDeferral()?;
                a.GetRequestAsync()?.get()?.RespondWithValue(&buf(&[0x01])?)?; // report protocol
                d.Complete()?;
            }
            Ok(())
        }))?;
        let report = add_char(&service, 0x2A4D, P::Read | P::Notify, None)?; // Report (input)
        report.ReadRequested(&TypedEventHandler::new(|_s: &Option<GattLocalCharacteristic>, a: &Option<GattReadRequestedEventArgs>| {
            if let Some(a) = a {
                let d = a.GetDeferral()?;
                a.GetRequestAsync()?.get()?.RespondWithValue(&buf(&[0, 0, 0, 0])?)?;
                d.Complete()?;
            }
            Ok(())
        }))?;
        let dp = GattLocalDescriptorParameters::new()?;
        dp.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
        dp.SetStaticValue(&buf(&[if keyboard { 0x01 } else { 0x00 }, 0x01])?)?; // Report Reference: mouse id, input
        report.CreateDescriptorAsync(uuid16(0x2908), &dp)?.get()?;

        let leds = Arc::new(AtomicU16::new(0));
        let debug = std::env::var_os("SCRCPY_IOS_DEBUG_NAV").is_some();
        let kbd = if keyboard {
            let input = add_char(&service, 0x2A4D, P::Read | P::Notify, None)?; // keyboard input report
            input.ReadRequested(&TypedEventHandler::new(|_s: &Option<GattLocalCharacteristic>, a: &Option<GattReadRequestedEventArgs>| {
                if let Some(a) = a {
                    let d = a.GetDeferral()?;
                    a.GetRequestAsync()?.get()?.RespondWithValue(&buf(&[0; 8])?)?;
                    d.Complete()?;
                }
                Ok(())
            }))?;
            let dp = GattLocalDescriptorParameters::new()?;
            dp.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
            dp.SetStaticValue(&buf(&[0x02, 0x01])?)?; // Report Reference: id 2, input
            input.CreateDescriptorAsync(uuid16(0x2908), &dp)?.get()?;

            // LED state (Caps Lock ...) written by the iPhone: remembered
            let led_report = add_char(&service, 0x2A4D, P::Read | P::Write | P::WriteWithoutResponse, None)?;
            led_report.ReadRequested(&TypedEventHandler::new(|_s: &Option<GattLocalCharacteristic>, a: &Option<GattReadRequestedEventArgs>| {
                if let Some(a) = a {
                    let d = a.GetDeferral()?;
                    a.GetRequestAsync()?.get()?.RespondWithValue(&buf(&[0])?)?;
                    d.Complete()?;
                }
                Ok(())
            }))?;
            let led_state = leds.clone();
            led_report.WriteRequested(&TypedEventHandler::new(move |_s: &Option<GattLocalCharacteristic>, a: &Option<GattWriteRequestedEventArgs>| {
                if let Some(a) = a {
                    let d = a.GetDeferral()?;
                    let request = a.GetRequestAsync()?.get()?;
                    let value = request.Value()?;
                    if value.Length()? > 0 {
                        let byte = DataReader::FromBuffer(&value)?.ReadByte()?;
                        let before = led_state.swap(LEDS_KNOWN | byte as u16, Ordering::SeqCst);
                        if debug && before != (LEDS_KNOWN | byte as u16) {
                            eprintln!("scrcpy-ios[kbd]: the iPhone set the keyboard LEDs to {byte:#04x}");
                        }
                    }
                    if request.Option()? == GattWriteOption::WriteWithResponse {
                        request.Respond()?;
                    }
                    d.Complete()?;
                }
                Ok(())
            }))?;
            let dp = GattLocalDescriptorParameters::new()?;
            dp.SetReadProtectionLevel(GattProtectionLevel::EncryptionRequired)?;
            dp.SetStaticValue(&buf(&[0x02, 0x02])?)?; // Report Reference: id 2, output
            led_report.CreateDescriptorAsync(uuid16(0x2908), &dp)?.get()?;
            Some(input)
        } else {
            None
        };

        let subscribers = Arc::new(AtomicUsize::new(0));
        {
            let subscribers = subscribers.clone();
            report.SubscribedClientsChanged(&TypedEventHandler::new(move |s: &Option<GattLocalCharacteristic>, _| {
                if let Some(s) = s {
                    let n = s.SubscribedClients()?.Size()? as usize;
                    let before = subscribers.swap(n, Ordering::SeqCst);
                    if n > 0 && before == 0 {
                        println!("scrcpy-ios: iPhone connected over Bluetooth ({})", if keyboard { "mouse + keyboard" } else { "mouse" });
                    } else if n == 0 && before > 0 {
                        println!("scrcpy-ios: iPhone Bluetooth disconnected, waiting for it to reconnect");
                    }
                }
                Ok(())
            }))?;
        }

        start_advertising(&provider)?;

        // Advertising stops while a client is connected and can end after a disconnect: restart it
        // whenever nobody is connected and Windows is not advertising, so the iPhone can reconnect.
        let stop = Arc::new(AtomicBool::new(false));
        let watchdog = {
            let (stop, subscribers, provider) = (stop.clone(), subscribers.clone(), provider.clone());
            thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_secs(2));
                    if subscribers.load(Ordering::SeqCst) == 0 && !is_advertising(&provider) {
                        let _ = start_advertising(&provider);
                    }
                }
            })
        };

        Ok(BleMouse { report, kbd, provider, subscribers, leds, stop, send_lock: Mutex::new(()), watchdog: Some(watchdog) })
    }

    /// Keyboard LEDs as the iPhone last set them, `None` until it has.
    pub fn leds(&self) -> Option<u8> {
        let v = self.leds.load(Ordering::SeqCst);
        (v & LEDS_KNOWN != 0).then_some(v as u8)
    }

    pub fn is_connected(&self) -> bool {
        self.subscribers.load(Ordering::SeqCst) > 0
    }

    /// Sends one mouse report. Relative movement and wheel are signed units, `buttons` is a bit mask.
    pub fn send(&self, buttons: u8, dx: i8, dy: i8, wheel: i8) -> std::result::Result<(), String> {
        let _guard = self.send_lock.lock().unwrap_or_else(|e| e.into_inner());
        let b = buf(&[buttons, dx as u8, dy as u8, wheel as u8]).map_err(|e| e.message())?;
        wait_delivered(self.report.NotifyValueAsync(&b).map_err(|e| e.message())?)
    }
}

impl BleMouse {
    /// Sends a keyboard input report ([modifiers, 0, key1..key6]); an error if the keyboard is not enabled.
    pub fn send_key(&self, report: &[u8; 8]) -> std::result::Result<(), String> {
        let kbd = self.kbd.as_ref().ok_or("keyboard is not enabled")?;
        let _guard = self.send_lock.lock().unwrap_or_else(|e| e.into_inner());
        let b = buf(report).map_err(|e| e.message())?;
        wait_delivered(kbd.NotifyValueAsync(&b).map_err(|e| e.message())?)
    }
}

impl Drop for BleMouse {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.send(0, 0, 0, 0); // release anything still held
        let _ = self.send_key(&[0; 8]);
        let _ = self.provider.StopAdvertising();
        if let Some(h) = self.watchdog.take() {
            let _ = h.join();
        }
    }
}
