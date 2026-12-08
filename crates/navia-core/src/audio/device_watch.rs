//! reports output device changes so a device list can refresh while it's open.
//! on Linux it listens to the pulse protocol, which PipeWire also serves. on Windows it registers
//! an `IMMNotificationClient` with WASAPI. elsewhere [`watch`] returns `None`.

/// Stops watching when dropped.
pub struct DeviceWatch {
    #[cfg(target_os = "linux")]
    socket: std::os::unix::net::UnixStream,
    #[cfg(any(target_os = "linux", windows))]
    threads: Vec<std::thread::JoinHandle<()>>,
    #[cfg(windows)]
    stop: Option<std::sync::mpsc::Sender<()>>,
}

/// Changes that arrive this close together are reported once.
#[cfg(any(target_os = "linux", windows))]
const SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// calls `on_change` once per burst of changes sent on `rx`, until every sender is gone.
#[cfg(any(target_os = "linux", windows))]
fn settle_thread(rx: std::sync::mpsc::Receiver<()>, on_change: impl Fn() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("navia-device-notify".into())
        .spawn(move || {
            while rx.recv().is_ok() {
                while rx.recv_timeout(SETTLE).is_ok() {}
                on_change();
            }
        })
        .ok()
}

/// Calls `on_change` on a background thread whenever outputs or the default output change.
/// `None` when there is no sound server to watch.
#[cfg(target_os = "linux")]
pub fn watch(on_change: impl Fn() + Send + 'static) -> Option<DeviceWatch> {
    use std::io::BufReader;
    use std::os::unix::net::UnixStream;

    use pulseaudio::protocol::{self, Command, SubscriptionEventFacility as Facility, SubscriptionEventType as Kind, SubscriptionMask};

    let path = pulseaudio::socket_path_from_env()?;
    let stream = UnixStream::connect(path).ok()?;
    // The handshake must not hang the caller if the server is stuck.
    stream.set_read_timeout(Some(std::time::Duration::from_secs(2))).ok()?;
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let cookie = pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
    let auth = protocol::AuthParams { version: protocol::MAX_VERSION, supports_shm: false, supports_memfd: false, cookie };
    protocol::write_command_message(reader.get_mut(), 0, &Command::Auth(auth), protocol::MAX_VERSION).ok()?;
    let (_, reply) = protocol::read_reply_message::<protocol::AuthReply>(&mut reader, protocol::MAX_VERSION).ok()?;
    let version = protocol::MAX_VERSION.min(reply.version);
    let mut props = protocol::Props::new();
    props.set(protocol::Prop::ApplicationName, c"Navia device watch");
    protocol::write_command_message(reader.get_mut(), 1, &Command::SetClientName(props), version).ok()?;
    protocol::read_reply_message::<protocol::SetClientNameReply>(&mut reader, version).ok()?;
    protocol::write_command_message(reader.get_mut(), 2, &Command::Subscribe(SubscriptionMask::SINK | SubscriptionMask::SERVER), version).ok()?;
    protocol::read_ack_message(&mut reader).ok()?;

    let relevant = |command: &Command| match command {
        Command::SubscribeEvent(e) => matches!((e.event_facility, e.event_type), (Facility::Sink, Kind::New | Kind::Removed) | (Facility::Server, _)),
        _ => false,
    };
    // The reader blocks on the socket, and the other thread lets a burst of changes settle.
    stream.set_read_timeout(None).ok()?;
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let reader_thread = std::thread::Builder::new()
        .name("navia-device-watch".into())
        .spawn(move || {
            while let Ok((_, command)) = protocol::read_command_message(&mut reader, version) {
                if relevant(&command) && tx.send(()).is_err() {
                    return;
                }
            }
        })
        .ok()?;
    let notify_thread = settle_thread(rx, on_change)?;
    Some(DeviceWatch { socket: stream, threads: vec![reader_thread, notify_thread] })
}

#[cfg(windows)]
mod wasapi {
    use std::sync::mpsc::Sender;

    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{DEVICE_STATE, EDataFlow, ERole, IMMNotificationClient, IMMNotificationClient_Impl, eRender};
    use windows::core::PCWSTR;

    /// sends on every change to the output endpoints or the default output.
    #[windows::core::implement(IMMNotificationClient)]
    pub(super) struct Client(pub(super) Sender<()>);

    impl IMMNotificationClient_Impl for Client_Impl {
        fn OnDeviceStateChanged(&self, _id: &PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
            let _ = self.0.send(());
            Ok(())
        }

        fn OnDeviceAdded(&self, _id: &PCWSTR) -> windows::core::Result<()> {
            let _ = self.0.send(());
            Ok(())
        }

        fn OnDeviceRemoved(&self, _id: &PCWSTR) -> windows::core::Result<()> {
            let _ = self.0.send(());
            Ok(())
        }

        fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _role: ERole, _id: &PCWSTR) -> windows::core::Result<()> {
            if flow == eRender {
                let _ = self.0.send(());
            }
            Ok(())
        }

        fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> windows::core::Result<()> {
            Ok(())
        }
    }
}

/// calls `on_change` on a background thread whenever outputs or the default output change.
/// `None` when the endpoint enumerator can't be had.
#[cfg(windows)]
pub fn watch(on_change: impl Fn() + Send + 'static) -> Option<DeviceWatch> {
    use std::sync::mpsc::channel;

    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, IMMNotificationClient, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};

    let (tx, rx) = channel::<()>();
    let (stop, stopped) = channel::<()>();
    let (ready_tx, ready) = channel::<bool>();
    // the registration lives on its own thread in the multithreaded apartment, whatever the caller's apartment is.
    let com_thread = std::thread::Builder::new()
        .name("navia-device-watch".into())
        .spawn(move || unsafe {
            let joined = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let registered = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL).and_then(|enumerator| {
                let client: IMMNotificationClient = wasapi::Client(tx).into();
                enumerator.RegisterEndpointNotificationCallback(&client).map(|()| (enumerator, client))
            });
            let _ = ready_tx.send(registered.is_ok());
            if let Ok((enumerator, client)) = registered {
                let _ = stopped.recv();
                let _ = enumerator.UnregisterEndpointNotificationCallback(&client);
            }
            if joined {
                CoUninitialize();
            }
        })
        .ok()?;
    if !ready.recv().unwrap_or(false) {
        let _ = com_thread.join();
        return None;
    }
    // not joined: it ends with the last sender, when the system lets go of the client.
    settle_thread(rx, on_change)?;
    Some(DeviceWatch { threads: vec![com_thread], stop: Some(stop) })
}

#[cfg(windows)]
impl Drop for DeviceWatch {
    fn drop(&mut self) {
        self.stop.take();
        self.threads.drain(..).for_each(|t| {
            let _ = t.join();
        });
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn watch(_on_change: impl Fn() + Send + 'static) -> Option<DeviceWatch> {
    None
}

#[cfg(target_os = "linux")]
impl Drop for DeviceWatch {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(std::net::Shutdown::Both);
        self.threads.drain(..).for_each(|t| {
            let _ = t.join();
        });
    }
}
