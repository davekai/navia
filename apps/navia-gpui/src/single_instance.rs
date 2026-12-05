
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

pub struct Activation {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub token: Option<String>,
}

pub struct Instance {
    pub activations: UnboundedReceiver<Activation>,
    pub guard: imp::Guard,
}

pub fn claim() -> Option<Instance> {
    let (sender, activations) = unbounded();
    if std::env::var_os("NAVIA_MULTI_INSTANCE").is_some_and(|v| v == "1") {
        return Some(Instance { activations, guard: imp::Guard::none() });
    }
    match imp::claim(&key(), sender) {
        imp::Claim::First(guard) => Some(Instance { activations, guard }),
        imp::Claim::HandedOff => None,
        imp::Claim::Unknown => Some(Instance { activations, guard: imp::Guard::none() }),
    }
}

fn key() -> String {
    let id = navia_core::client::APP_ID;
    match std::env::var_os("NAVIA_CONFIG_DIR") {
        None => id.to_string(),
        Some(dir) => format!("{id}.C{:016x}", fnv1a(dir.as_encoded_bytes())),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, b| (hash ^ u64::from(*b)).wrapping_mul(0x100000001b3))
}

#[cfg(target_os = "linux")]
pub mod imp {
    use super::{Activation, UnboundedSender};
    use std::collections::HashMap;
    use zbus::blocking::{Connection, connection::Builder};
    use zbus::fdo::{RequestNameFlags, RequestNameReply};
    use zbus::zvariant::{OwnedValue, Value};

    pub enum Claim {
        First(Guard),
        HandedOff,
        Unknown,
    }

    pub struct Guard(#[allow(dead_code)] Option<Connection>);

    impl Guard {
        pub fn none() -> Self {
            Guard(None)
        }
    }

    const ACTIVATION_TOKEN_ENV: &str = "XDG_ACTIVATION_TOKEN";

    fn object_path(name: &str) -> String {
        format!("/{}", name.replace('.', "/"))
    }

    struct Application(UnboundedSender<Activation>);

    #[zbus::interface(name = "org.freedesktop.Application")]
    impl Application {
        fn activate(&self, platform_data: HashMap<String, OwnedValue>) {
            let token = platform_data.get("activation-token").and_then(|v| String::try_from(v.clone()).ok());
            let _ = self.0.unbounded_send(Activation { token });
        }

        fn open(&self, _uris: Vec<String>, platform_data: HashMap<String, OwnedValue>) {
            self.activate(platform_data);
        }

        fn activate_action(&self, _action: String, _parameter: Vec<OwnedValue>, platform_data: HashMap<String, OwnedValue>) {
            self.activate(platform_data);
        }
    }

    pub fn claim(name: &str, sender: UnboundedSender<Activation>) -> Claim {
        let path = object_path(name);
        let built = Builder::session().and_then(|b| b.serve_at(path.as_str(), Application(sender))).and_then(|b| b.build());
        let connection = match built {
            Ok(connection) => connection,
            Err(e) => {
                eprintln!("navia: can't tell whether Navia is already running ({e})");
                return Claim::Unknown;
            }
        };
        match connection.request_name_with_flags(name, RequestNameFlags::DoNotQueue.into()) {
            Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Claim::First(Guard(Some(connection))),
            // zbus answers a name that's taken with an error, not `Exists`.
            Ok(_) | Err(zbus::Error::NameTaken) => {
                let token = std::env::var(ACTIVATION_TOKEN_ENV).ok().filter(|t| !t.is_empty());
                let mut data: HashMap<&str, Value> = HashMap::new();
                if let Some(token) = token {
                    data.insert("activation-token", Value::from(token.clone()));
                    data.insert("desktop-startup-id", Value::from(token));
                }
                match connection.call_method(Some(name), path.as_str(), Some("org.freedesktop.Application"), "Activate", &(data,)) {
                    Ok(_) => Claim::HandedOff,
                    Err(e) => {
                        eprintln!("navia: the running copy didn't answer ({e}); starting another");
                        Claim::Unknown
                    }
                }
            }
            Err(e) => {
                eprintln!("navia: can't tell whether Navia is already running ({e})");
                Claim::Unknown
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub mod imp {
    use super::{Activation, UnboundedSender};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_INBOUND, ReadFile, WriteFile};
    use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW};
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::{CreateMutexW, GetCurrentProcessId};
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

    pub enum Claim {
        First(Guard),
        HandedOff,
        Unknown,
    }

    pub struct Guard(#[allow(dead_code)] Option<isize>);

    impl Guard {
        pub fn none() -> Self {
            Guard(None)
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    const ACTIVATE: &[u8] = b"activate";

    pub fn claim(name: &str, sender: UnboundedSender<Activation>) -> Claim {
        // local\ is per sign-in session, so each signed-in user has their own.
        let mutex_name = wide(&format!("Local\\{name}"));
        // pipe names are machine-wide, so the session goes in the name, as the mutex's Local\ does.
        let mut session = 0u32;
        // SAFETY: a valid out pointer.
        if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
            return Claim::Unknown;
        }
        let pipe_name = format!("\\\\.\\pipe\\{name}.S{session}");
        // SAFETY: plain Win32 calls with valid, nul-terminated names.
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
        if mutex.is_null() {
            return Claim::Unknown;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(mutex) };
            return if hand_off(&pipe_name) { Claim::HandedOff } else { Claim::Unknown };
        }
        let _ = std::thread::Builder::new().name("navia-instance".into()).spawn(move || serve(&pipe_name, sender));
        Claim::First(Guard(Some(mutex as isize)))
    }

    fn serve(pipe_name: &str, sender: UnboundedSender<Activation>) {
        let name = wide(pipe_name);
        let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE;
        loop {
            // SAFETY: a valid name, the handle is closed below.
            let pipe = unsafe { CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_INBOUND | first, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 0, 64, 0, std::ptr::null()) };
            if pipe == INVALID_HANDLE_VALUE {
                return;
            }
            first = 0;
            let connected = unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) } != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                let mut buf = [0u8; 64];
                let mut read = 0u32;
                let ok = unsafe { ReadFile(pipe, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read, std::ptr::null_mut()) } != 0;
                if ok && buf[..read as usize] == *ACTIVATE {
                    let _ = sender.unbounded_send(Activation { token: None });
                }
                unsafe { DisconnectNamedPipe(pipe) };
            }
            unsafe { CloseHandle(pipe) };
        }
    }

    fn hand_off(pipe_name: &str) -> bool {
        let name = wide(pipe_name);
        // about five seconds: a copy launched a moment before may not have made its pipe yet.
        for _ in 0..20 {
            // SAFETY: a valid name, the handle is closed below.
            let pipe: HANDLE = unsafe { CreateFileW(name.as_ptr(), GENERIC_WRITE, 0, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut()) };
            if pipe == INVALID_HANDLE_VALUE {
                // waiting on a pipe that doesn't exist yet returns at once, so that case sleeps.
                if unsafe { GetLastError() } == ERROR_PIPE_BUSY {
                    unsafe { WaitNamedPipeW(name.as_ptr(), 250) };
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                continue;
            }
            let mut pid = 0u32;
            if unsafe { GetNamedPipeServerProcessId(pipe, &mut pid) } != 0 {
                unsafe { AllowSetForegroundWindow(pid) };
            }
            let mut written = 0u32;
            let ok = unsafe { WriteFile(pipe, ACTIVATE.as_ptr(), ACTIVATE.len() as u32, &mut written, std::ptr::null_mut()) } != 0;
            unsafe { CloseHandle(pipe) };
            return ok;
        }
        false
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub mod imp {
    use super::{Activation, UnboundedSender};

    pub enum Claim {
        #[allow(dead_code)]
        First(Guard),
        #[allow(dead_code)]
        HandedOff,
        Unknown,
    }

    pub struct Guard;

    impl Guard {
        pub fn none() -> Self {
            Guard
        }
    }

    pub fn claim(_name: &str, _sender: UnboundedSender<Activation>) -> Claim {
        Claim::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settings_folder_gets_its_own_valid_bus_name() {
        let name = format!("{}.C{:016x}", navia_core::client::APP_ID, fnv1a(b"/tmp/a"));
        assert!(zbus_names_ok(&name));
        assert_ne!(fnv1a(b"/tmp/a"), fnv1a(b"/tmp/b"));
    }

    fn zbus_names_ok(name: &str) -> bool {
        name.split('.').all(|part| !part.is_empty() && !part.starts_with(|c: char| c.is_ascii_digit()) && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    }
}
