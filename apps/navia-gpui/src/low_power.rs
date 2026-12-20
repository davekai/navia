
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use gpui::App;

static SYSTEM: AtomicBool = AtomicBool::new(false);
static FORCED: AtomicU8 = AtomicU8::new(0);

pub fn on() -> bool {
    match FORCED.load(Ordering::Relaxed) {
        1 => true,
        2 => false,
        _ => SYSTEM.load(Ordering::Relaxed),
    }
}

pub fn force(cx: &mut App, value: &str) {
    let before = on();
    FORCED.store(forced_from(value), Ordering::Relaxed);
    changed(cx, before);
}

fn forced_from(value: &str) -> u8 {
    match value {
        "1" => 1,
        "0" => 2,
        _ => 0,
    }
}

fn set_system(cx: &mut App, value: bool) {
    let before = on();
    SYSTEM.store(value, Ordering::Relaxed);
    changed(cx, before);
}

fn changed(cx: &mut App, before: bool) {
    let now = on();
    if now != before {
        eprintln!("navia: low power {}", if now { "on" } else { "off" });
        cx.refresh_windows();
    }
}

pub fn watch(shell: gpui::WeakEntity<crate::shell::Shell>, cx: &mut App) {
    use futures::StreamExt;
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<bool>();
    imp::watch(tx);
    cx.spawn(async move |cx| {
        while let Some(value) = rx.next().await {
            cx.update(|cx| {
                set_system(cx, value);
                let _ = shell.update(cx, |shell, cx| shell.notify_visual(cx));
            });
        }
    })
    .detach();
}

/// Linux: the power-saver profile, through the desktop portal (also in a sandbox) and from power-profiles-daemon
/// itself, which GNOME and KDE both switch (tuned-ppd serves the same names), for desktops without the portal.
#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use futures::channel::mpsc::UnboundedSender;
    use zbus::zvariant::OwnedValue;

    #[derive(Default)]
    struct Sources {
        portal: AtomicBool,
        profiles: AtomicBool,
    }

    impl Sources {
        fn send(&self, tx: &UnboundedSender<bool>) -> bool {
            tx.unbounded_send(self.portal.load(Ordering::Relaxed) || self.profiles.load(Ordering::Relaxed)).is_ok()
        }
    }

    pub fn watch(tx: UnboundedSender<bool>) {
        let sources = Arc::new(Sources::default());
        let (portal_tx, portal_sources) = (tx.clone(), sources.clone());
        let _ = std::thread::Builder::new().name("navia-power-portal".into()).spawn(move || {
            let Ok(connection) = zbus::blocking::Connection::session() else { return };
            let Ok(proxy) = zbus::blocking::Proxy::new(&connection, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.PowerProfileMonitor") else { return };
            for change in proxy.receive_property_changed::<bool>("power-saver-enabled") {
                if let Ok(value) = change.get() {
                    portal_sources.portal.store(value, Ordering::Relaxed);
                    if !portal_sources.send(&portal_tx) {
                        return;
                    }
                }
            }
        });
        let _ = std::thread::Builder::new().name("navia-power-profiles".into()).spawn(move || watch_profiles(&tx, &sources));
    }

    fn watch_profiles(tx: &UnboundedSender<bool>, sources: &Sources) {
        let Ok(connection) = zbus::blocking::Connection::system() else { return };
        let Ok(bus) = zbus::blocking::fdo::DBusProxy::new(&connection) else { return };
        // only a daemon already running: asking would start one through activation.
        let running = [("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles"), ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles")]
            .into_iter()
            .find(|(name, _)| zbus::names::BusName::try_from(*name).is_ok_and(|n| bus.name_has_owner(n).unwrap_or(false)));
        let Some((name, path)) = running else { return };
        let Ok(interface) = zbus::names::InterfaceName::try_from(name) else { return };
        let Ok(properties) = zbus::blocking::fdo::PropertiesProxy::builder(&connection).destination(name).and_then(|b| b.path(path)).and_then(|b| b.build()) else { return };
        let Ok(changes) = properties.receive_properties_changed() else { return };
        let apply = |values: &HashMap<String, OwnedValue>| {
            if let Some(profile) = values.get("ActiveProfile").and_then(|v| String::try_from(v.clone()).ok()) {
                sources.profiles.store(profile == "power-saver", Ordering::Relaxed);
                sources.send(tx);
            }
            if let Some(reasons) = values.get("PerformanceDegraded").and_then(|v| String::try_from(v.clone()).ok()) {
                crate::thermal::profiles_degraded(&reasons);
            }
        };
        let Ok(all) = properties.get_all(interface.clone().into()) else { return };
        apply(&all);
        for change in changes {
            let Ok(args) = change.args() else { continue };
            if args.interface_name == interface {
                let values: HashMap<String, OwnedValue> = args.changed_properties.iter().filter_map(|(k, v)| Some((k.to_string(), v.try_to_owned().ok()?))).collect();
                apply(&values);
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::OnceLock;

    use futures::channel::mpsc::UnboundedSender;
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, PowerSettingRegisterNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::SystemServices::GUID_POWER_SAVING_STATUS;
    use windows_sys::Win32::UI::WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK;

    const GUID_ENERGY_SAVER_STATUS: GUID = GUID::from_u128(0x550e8400_e29b_41d4_a716_446655440000);
    const PBT_POWERSETTINGCHANGE: u32 = 0x8013;

    static SENDER: OnceLock<UnboundedSender<bool>> = OnceLock::new();
    static SAVING: AtomicU32 = AtomicU32::new(0);
    static ENERGY: AtomicU32 = AtomicU32::new(0);

    fn send() {
        if let Some(tx) = SENDER.get() {
            let _ = tx.unbounded_send(SAVING.load(Ordering::Relaxed) != 0 || ENERGY.load(Ordering::Relaxed) != 0);
        }
    }

    fn same(a: &GUID, b: &GUID) -> bool {
        (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
    }

    unsafe extern "system" fn callback(_context: *const core::ffi::c_void, kind: u32, setting: *const core::ffi::c_void) -> u32 {
        if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
            // SAFETY: for PBT_POWERSETTINGCHANGE the system passes a POWERBROADCAST_SETTING with a DWORD of data.
            let setting = unsafe { &*(setting as *const POWERBROADCAST_SETTING) };
            if setting.DataLength >= 4 {
                let value = unsafe { std::ptr::read_unaligned(setting.Data.as_ptr() as *const u32) };
                let guid = setting.PowerSetting;
                if same(&guid, &GUID_POWER_SAVING_STATUS) {
                    SAVING.store(value, Ordering::Relaxed);
                } else if same(&guid, &GUID_ENERGY_SAVER_STATUS) {
                    ENERGY.store(value, Ordering::Relaxed);
                }
                send();
            }
        }
        0
    }

    pub fn watch(tx: UnboundedSender<bool>) {
        if SENDER.set(tx).is_err() {
            return;
        }
        let mut status: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
        // SystemStatusFlag is 1 while battery saver (or energy saver) is on.
        if unsafe { GetSystemPowerStatus(&mut status) } != 0 {
            SAVING.store(u32::from(status.SystemStatusFlag), Ordering::Relaxed);
            send();
        }
        let params: &'static DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS = Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(callback), Context: std::ptr::null_mut() }));
        for guid in [GUID_POWER_SAVING_STATUS, GUID_ENERGY_SAVER_STATUS] {
            let mut handle = std::ptr::null_mut();
            // fails on systems without that setting, which then just stays off.
            let _ = unsafe { PowerSettingRegisterNotification(&guid, DEVICE_NOTIFY_CALLBACK, params as *const _ as _, &mut handle) };
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod imp {
    pub fn watch(_tx: futures::channel::mpsc::UnboundedSender<bool>) {}
}
