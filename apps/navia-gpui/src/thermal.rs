//! the system running hot. motion art goes still while it does, and for `HEAT_HOLD` after, so it doesn't flicker.
//! the signal stands for the Mac's Heavy thermal pressure: the system slowing itself down to cool, which a busy machine
//! that keeps cool never reaches.
//! - Linux: a thermal zone past a passive or hot trip point (the kernel or thermald throttling to cool), followed
//!   through the kernel's thermal netlink events, or power-profiles-daemon's `high-operating-temperature` reason.
//! - Windows: an ACPI thermal zone limiting performance for heat (its passive cooling), read every `POLL`.
//!
//! watched only in builds with video, the one thing it gates.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use gpui::App;

/// the Mac's thermal pressure scale: nominal 0, moderate 1, heavy 2. the system's reads 0 or `HEAVY`.
const HEAVY: u8 = 2;
const UNSET: u8 = u8::MAX;

static ZONES: AtomicBool = AtomicBool::new(false);
static DEGRADED: AtomicBool = AtomicBool::new(false);
static FORCED: AtomicU8 = AtomicU8::new(UNSET);
static HOT: AtomicBool = AtomicBool::new(false);

thread_local! {
    static COOLING: std::cell::RefCell<Option<gpui::Task<()>>> = const { std::cell::RefCell::new(None) };
    static SHELL: std::cell::RefCell<Option<gpui::WeakEntity<crate::shell::Shell>>> = const { std::cell::RefCell::new(None) };
}

static DEGRADED_SENDER: std::sync::OnceLock<futures::channel::mpsc::UnboundedSender<Signal>> = std::sync::OnceLock::new();

enum Signal {
    Zones(bool),
    Degraded(bool),
}

/// motion art should hold still.
pub fn hot() -> bool {
    HOT.load(Ordering::Relaxed)
}

/// the system's level, as the Mac's thermal pressure.
pub fn system_level() -> u8 {
    if ZONES.load(Ordering::Relaxed) || DEGRADED.load(Ordering::Relaxed) { HEAVY } else { 0 }
}

fn level() -> u8 {
    match FORCED.load(Ordering::Relaxed) {
        UNSET => system_level(),
        forced => forced,
    }
}

/// for check runs: a level that stands in for the system's (`0` to `4`), or `system` to follow it again.
pub fn force(cx: &mut App, value: &str) {
    FORCED.store(value.parse().unwrap_or(UNSET), Ordering::Relaxed);
    update(cx);
}

/// power-profiles-daemon's degraded reasons, from the power profile watcher.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn profiles_degraded(reasons: &str) {
    let hot = reasons.split(',').any(|r| r.trim() == "high-operating-temperature");
    if let Some(tx) = DEGRADED_SENDER.get() {
        let _ = tx.unbounded_send(Signal::Degraded(hot));
    }
}

/// hot from Heavy up. once it drops, hot holds `HEAT_HOLD` more, not restarted by later drops.
fn update(cx: &mut App) {
    if level() >= HEAVY {
        COOLING.with(|c| c.borrow_mut().take());
        set(cx, true);
    } else if hot() && COOLING.with(|c| c.borrow().is_none()) {
        let task = cx.spawn(async move |cx| {
            cx.background_executor().timer(crate::theme::motion::duration(crate::theme::motion::HEAT_HOLD)).await;
            cx.update(|cx| {
                COOLING.with(|c| c.borrow_mut().take());
                set(cx, false);
                notify_shell(cx);
            });
        });
        COOLING.with(|c| *c.borrow_mut() = Some(task));
    }
}

fn set(cx: &mut App, value: bool) {
    if HOT.swap(value, Ordering::Relaxed) == value {
        return;
    }
    eprintln!("navia: heat {}", if value { "on" } else { "off" });
    cx.refresh_windows();
}

/// the shell's slots are cached, so a change from outside it tells it too.
fn notify_shell(cx: &mut App) {
    if let Some(shell) = SHELL.with(|s| s.borrow().clone()) {
        let _ = shell.update(cx, |shell, cx| shell.notify_visual(cx));
    }
}

pub fn watch(shell: gpui::WeakEntity<crate::shell::Shell>, cx: &mut App) {
    use futures::StreamExt;
    SHELL.with(|s| *s.borrow_mut() = Some(shell));
    if !cfg!(feature = "video") {
        return;
    }
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<Signal>();
    let _ = DEGRADED_SENDER.set(tx.clone());
    imp::watch(tx);
    cx.spawn(async move |cx| {
        while let Some(signal) = rx.next().await {
            let before = system_level();
            match signal {
                Signal::Zones(v) => ZONES.store(v, Ordering::Relaxed),
                Signal::Degraded(v) => DEGRADED.store(v, Ordering::Relaxed),
            }
            if system_level() != before {
                eprintln!("navia: thermal level {}", system_level());
            }
            cx.update(|cx| {
                update(cx);
                notify_shell(cx);
            });
        }
    })
    .detach();
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    use std::time::Duration;

    use futures::channel::mpsc::UnboundedSender;

    use super::Signal;

    /// how often zones are read when the kernel has no thermal netlink to say when a trip is crossed.
    const POLL: Duration = Duration::from_secs(10);
    const THERMAL: &str = "/sys/class/thermal";

    // <linux/thermal.h>: events and attributes of the "thermal" generic netlink family.
    const EVENT_TZ_CREATE: u8 = 1;
    const EVENT_TZ_DELETE: u8 = 2;
    const EVENT_TZ_DISABLE: u8 = 3;
    const EVENT_TZ_ENABLE: u8 = 4;
    const EVENT_TZ_TRIP_UP: u8 = 5;
    const EVENT_TZ_TRIP_DOWN: u8 = 6;
    const EVENT_TZ_TRIP_CHANGE: u8 = 7;
    const EVENT_TZ_TRIP_ADD: u8 = 8;
    const EVENT_TZ_TRIP_DELETE: u8 = 9;
    const ATTR_TZ_ID: u16 = 2;
    const ATTR_TZ_TRIP_ID: u16 = 5;

    /// a trip point where cooling slows the machine: `passive` (throttling) or `hot`. `active` trips run fans, which a
    /// busy machine does all the time, and `critical` shuts it down.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Trip {
        pub temp: i64,
        pub hyst: i64,
    }

    /// enabled zones by id, with their slowing trips by trip id.
    #[derive(Default, Debug)]
    pub struct Zones {
        pub trips: HashMap<u32, HashMap<u32, Trip>>,
        /// (zone, trip) pairs the temperature is past.
        pub crossed: HashSet<(u32, u32)>,
    }

    impl Zones {
        pub fn read(root: &Path) -> Zones {
            let mut zones = Zones::default();
            let Ok(entries) = std::fs::read_dir(root) else { return zones };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|n| n.strip_prefix("thermal_zone")).and_then(|n| n.parse::<u32>().ok()) else { continue };
                let dir = entry.path();
                let text = |file: &str| std::fs::read_to_string(dir.join(file)).map(|s| s.trim().to_string()).ok();
                if text("mode").as_deref() == Some("disabled") {
                    continue;
                }
                let mut trips = HashMap::new();
                for n in 0.. {
                    let Some(kind) = text(&format!("trip_point_{n}_type")) else { break };
                    let temp = text(&format!("trip_point_{n}_temp")).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
                    // a trip at 0 or below is unset, as on x86_pkg_temp until thermald places one.
                    if (kind == "passive" || kind == "hot") && temp > 0 {
                        let hyst = text(&format!("trip_point_{n}_hyst")).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0).max(0);
                        trips.insert(n, Trip { temp, hyst });
                    }
                }
                if trips.is_empty() {
                    continue;
                }
                if let Some(now) = text("temp").and_then(|t| t.parse::<i64>().ok()) {
                    zones.crossed.extend(trips.iter().filter(|(_, t)| now >= t.temp).map(|(n, _)| (id, *n)));
                }
                zones.trips.insert(id, trips);
            }
            zones
        }

        /// reads the zones again, keeping a crossed trip crossed until the temperature is below it by its hysteresis.
        fn reread(&mut self, root: &Path) {
            let old = std::mem::take(&mut self.crossed);
            *self = Zones::read(root);
            for (zone, trip) in old {
                let Some(t) = self.trips.get(&zone).and_then(|z| z.get(&trip)) else { continue };
                let now = std::fs::read_to_string(root.join(format!("thermal_zone{zone}/temp"))).ok().and_then(|s| s.trim().parse::<i64>().ok());
                if now.is_some_and(|now| now > t.temp - t.hyst) {
                    self.crossed.insert((zone, trip));
                }
            }
        }

        fn hot(&self) -> bool {
            !self.crossed.is_empty()
        }

        /// applies one thermal event. false when it asks for the zones to be read again.
        pub fn apply(&mut self, cmd: u8, zone: Option<u32>, trip: Option<u32>) -> bool {
            match (cmd, zone, trip) {
                (EVENT_TZ_TRIP_UP, Some(zone), Some(trip)) if self.trips.get(&zone).is_some_and(|z| z.contains_key(&trip)) => {
                    self.crossed.insert((zone, trip));
                }
                (EVENT_TZ_TRIP_DOWN, Some(zone), Some(trip)) => {
                    self.crossed.remove(&(zone, trip));
                }
                (EVENT_TZ_DELETE | EVENT_TZ_DISABLE, Some(zone), _) => {
                    self.trips.remove(&zone);
                    self.crossed.retain(|(z, _)| *z != zone);
                }
                (EVENT_TZ_CREATE | EVENT_TZ_ENABLE | EVENT_TZ_TRIP_CHANGE | EVENT_TZ_TRIP_ADD | EVENT_TZ_TRIP_DELETE, _, _) => return false,
                _ => {}
            }
            true
        }
    }

    pub fn watch(tx: UnboundedSender<Signal>) {
        let _ = std::thread::Builder::new().name("navia-thermal".into()).spawn(move || {
            let root = Path::new(THERMAL);
            let mut zones = Zones::read(root);
            let mut sent = zones.hot();
            if tx.unbounded_send(Signal::Zones(sent)).is_err() {
                return;
            }
            let socket = netlink::Events::open();
            eprintln!("navia: thermal zones {} watched, events {}", zones.trips.len(), if socket.is_some() { "on" } else { "off" });
            loop {
                match &socket {
                    Some(socket) => match socket.next() {
                        Some(events) => {
                            for (cmd, zone, trip) in events {
                                if !zones.apply(cmd, zone, trip) {
                                    zones.reread(root);
                                }
                            }
                        }
                        // missed events: read where things stand.
                        None => zones.reread(root),
                    },
                    None => {
                        if zones.trips.is_empty() {
                            return;
                        }
                        std::thread::sleep(POLL);
                        zones.reread(root);
                    }
                }
                if zones.hot() != sent {
                    sent = zones.hot();
                    if tx.unbounded_send(Signal::Zones(sent)).is_err() {
                        return;
                    }
                }
            }
        });
    }

    /// the kernel's thermal events, through generic netlink, which any user may join.
    mod netlink {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

        use super::{ATTR_TZ_ID, ATTR_TZ_TRIP_ID};

        const GENL_ID_CTRL: u16 = 0x10;
        const CTRL_CMD_GETFAMILY: u8 = 3;
        const CTRL_ATTR_FAMILY_ID: u16 = 1;
        const CTRL_ATTR_FAMILY_NAME: u16 = 2;
        const CTRL_ATTR_MCAST_GROUPS: u16 = 7;
        const CTRL_ATTR_MCAST_GRP_NAME: u16 = 1;
        const CTRL_ATTR_MCAST_GRP_ID: u16 = 2;
        const NLMSG_ERROR: u16 = 2;
        const NLM_F_REQUEST: u16 = 1;
        const NLA_TYPE_MASK: u16 = 0x3fff;
        const HEADER: usize = 16;
        const GENL_HEADER: usize = 4;

        pub struct Events {
            fd: OwnedFd,
            family: u16,
        }

        /// the attributes in `data`, as (type, payload).
        fn attrs(mut data: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
            std::iter::from_fn(move || {
                if data.len() < 4 {
                    return None;
                }
                let len = u16::from_ne_bytes([data[0], data[1]]) as usize;
                let kind = u16::from_ne_bytes([data[2], data[3]]) & NLA_TYPE_MASK;
                if len < 4 || len > data.len() {
                    return None;
                }
                let payload = &data[4..len];
                data = &data[((len + 3) & !3).min(data.len())..];
                Some((kind, payload))
            })
        }

        fn u32_of(payload: &[u8]) -> Option<u32> {
            payload.get(..4).map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        }

        /// each message in a datagram, as (type, body after the netlink header).
        fn messages(mut data: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
            std::iter::from_fn(move || {
                if data.len() < HEADER {
                    return None;
                }
                let len = u32::from_ne_bytes([data[0], data[1], data[2], data[3]]) as usize;
                let kind = u16::from_ne_bytes([data[4], data[5]]);
                if len < HEADER || len > data.len() {
                    return None;
                }
                let body = &data[HEADER..len];
                data = &data[((len + 3) & !3).min(data.len())..];
                Some((kind, body))
            })
        }

        /// the thermal events in one datagram from `family`, as (event, zone, trip).
        pub fn events(data: &[u8], family: u16) -> Vec<(u8, Option<u32>, Option<u32>)> {
            messages(data)
                .filter(|(kind, body)| *kind == family && body.len() >= GENL_HEADER)
                .map(|(_, body)| {
                    let (mut zone, mut trip) = (None, None);
                    for (kind, payload) in attrs(&body[GENL_HEADER..]) {
                        match kind {
                            ATTR_TZ_ID => zone = u32_of(payload),
                            ATTR_TZ_TRIP_ID => trip = u32_of(payload),
                            _ => {}
                        }
                    }
                    (body[0], zone, trip)
                })
                .collect()
        }

        impl Events {
            pub fn open() -> Option<Events> {
                // SAFETY: plain socket calls on a descriptor this owns, with buffers sized as passed.
                unsafe {
                    let raw = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_GENERIC);
                    if raw < 0 {
                        return None;
                    }
                    let fd = OwnedFd::from_raw_fd(raw);
                    let mut addr: libc::sockaddr_nl = std::mem::zeroed();
                    addr.nl_family = libc::AF_NETLINK as u16;
                    if libc::bind(raw, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_nl>() as u32) < 0 {
                        return None;
                    }
                    let name = b"thermal\0";
                    let attr_len = 4 + name.len();
                    let total = HEADER + GENL_HEADER + ((attr_len + 3) & !3);
                    let mut request = vec![0u8; total];
                    request[0..4].copy_from_slice(&(total as u32).to_ne_bytes());
                    request[4..6].copy_from_slice(&GENL_ID_CTRL.to_ne_bytes());
                    request[6..8].copy_from_slice(&NLM_F_REQUEST.to_ne_bytes());
                    request[8..12].copy_from_slice(&1u32.to_ne_bytes());
                    request[HEADER] = CTRL_CMD_GETFAMILY;
                    request[HEADER + 1] = 1;
                    let at = HEADER + GENL_HEADER;
                    request[at..at + 2].copy_from_slice(&(attr_len as u16).to_ne_bytes());
                    request[at + 2..at + 4].copy_from_slice(&CTRL_ATTR_FAMILY_NAME.to_ne_bytes());
                    request[at + 4..at + attr_len].copy_from_slice(name);
                    if libc::send(raw, request.as_ptr() as *const _, request.len(), 0) < 0 {
                        return None;
                    }
                    let mut reply = vec![0u8; 8192];
                    let got = libc::recv(raw, reply.as_mut_ptr() as *mut _, reply.len(), 0);
                    if got <= 0 {
                        return None;
                    }
                    let (family, group) = family_and_group(&reply[..got as usize])?;
                    let group = group as libc::c_int;
                    if libc::setsockopt(raw, libc::SOL_NETLINK, libc::NETLINK_ADD_MEMBERSHIP, &group as *const _ as *const _, std::mem::size_of::<libc::c_int>() as u32) < 0 {
                        return None;
                    }
                    Some(Events { fd, family })
                }
            }

            /// waits for the next datagram's events. `None` when events were lost (the socket's buffer overran).
            pub fn next(&self) -> Option<Vec<(u8, Option<u32>, Option<u32>)>> {
                let mut buffer = vec![0u8; 8192];
                loop {
                    // SAFETY: reads into a buffer of the length passed.
                    let got = unsafe { libc::recv(self.fd.as_raw_fd(), buffer.as_mut_ptr() as *mut _, buffer.len(), 0) };
                    if got >= 0 {
                        return Some(events(&buffer[..got as usize], self.family));
                    }
                    match std::io::Error::last_os_error().raw_os_error() {
                        Some(libc::EINTR) => continue,
                        Some(libc::ENOBUFS) => return None,
                        // a socket that stopped working: wait as a poll would, and read the zones again.
                        _ => {
                            std::thread::sleep(super::POLL);
                            return None;
                        }
                    }
                }
            }
        }

        /// the family id and its "event" multicast group from the controller's answer.
        fn family_and_group(reply: &[u8]) -> Option<(u16, u32)> {
            let (kind, body) = messages(reply).next()?;
            if kind == NLMSG_ERROR || body.len() < GENL_HEADER {
                return None;
            }
            let mut family = None;
            let mut group = None;
            for (kind, payload) in attrs(&body[GENL_HEADER..]) {
                match kind {
                    CTRL_ATTR_FAMILY_ID => family = payload.get(..2).map(|b| u16::from_ne_bytes([b[0], b[1]])),
                    CTRL_ATTR_MCAST_GROUPS => {
                        for (_, one) in attrs(payload) {
                            let (mut name, mut id) = (None, None);
                            for (kind, value) in attrs(one) {
                                match kind {
                                    CTRL_ATTR_MCAST_GRP_NAME => name = Some(value.split(|b| *b == 0).next().unwrap_or_default()),
                                    CTRL_ATTR_MCAST_GRP_ID => id = u32_of(value),
                                    _ => {}
                                }
                            }
                            if name == Some(b"event".as_slice()) {
                                group = id;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some((family?, group?))
        }

        #[cfg(test)]
        mod tests {
            fn attr(kind: u16, payload: &[u8]) -> Vec<u8> {
                let mut out = ((4 + payload.len()) as u16).to_ne_bytes().to_vec();
                out.extend(kind.to_ne_bytes());
                out.extend(payload);
                out.resize((out.len() + 3) & !3, 0);
                out
            }

            #[test]
            fn trip_events_name_their_zone_and_trip() {
                let family = 0x1d;
                let mut body = vec![super::super::EVENT_TZ_TRIP_UP, 1, 0, 0];
                body.extend(attr(super::ATTR_TZ_ID, &3u32.to_ne_bytes()));
                body.extend(attr(super::ATTR_TZ_TRIP_ID, &1u32.to_ne_bytes()));
                body.extend(attr(3, &95_000i32.to_ne_bytes()));
                let mut message = ((16 + body.len()) as u32).to_ne_bytes().to_vec();
                message.extend((family as u16).to_ne_bytes());
                message.extend([0u8; 10]);
                message.extend(body);
                assert_eq!(super::events(&message, family), vec![(super::super::EVENT_TZ_TRIP_UP, Some(3), Some(1))]);
                assert!(super::events(&message, family + 1).is_empty());
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn zone(root: &Path, n: u32, temp: i64, mode: &str, trips: &[(&str, i64)]) {
            let dir = root.join(format!("thermal_zone{n}"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("temp"), format!("{temp}\n")).unwrap();
            std::fs::write(dir.join("mode"), format!("{mode}\n")).unwrap();
            for (i, (kind, at)) in trips.iter().enumerate() {
                std::fs::write(dir.join(format!("trip_point_{i}_type")), format!("{kind}\n")).unwrap();
                std::fs::write(dir.join(format!("trip_point_{i}_temp")), format!("{at}\n")).unwrap();
            }
        }

        /// fans running past an active trip, unset trips and disabled zones never count as hot, so a busy machine
        /// that keeps cool doesn't stop motion.
        #[test]
        fn only_slowing_trips_count() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            zone(root, 0, 70_000, "enabled", &[("active", 60_000), ("passive", 95_000), ("critical", 105_000)]);
            zone(root, 1, 50_000, "enabled", &[("passive", 0)]);
            zone(root, 2, 99_000, "disabled", &[("passive", 90_000)]);
            let mut zones = Zones::read(root);
            assert!(!zones.hot());
            assert_eq!(zones.trips.len(), 1);
            assert!(zones.apply(EVENT_TZ_TRIP_UP, Some(0), Some(0)));
            assert!(!zones.hot(), "an active trip");
            zones.apply(EVENT_TZ_TRIP_UP, Some(0), Some(1));
            assert!(zones.hot());
            zones.apply(EVENT_TZ_TRIP_DOWN, Some(0), Some(1));
            assert!(!zones.hot());
            zone(root, 0, 96_000, "enabled", &[("active", 60_000), ("passive", 95_000), ("critical", 105_000)]);
            assert!(Zones::read(root).hot());
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::time::Duration;

    use futures::channel::mpsc::UnboundedSender;
    use windows_sys::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };

    use super::Signal;

    /// Windows says nothing when a thermal zone starts cooling, so the counters are read this often.
    const POLL: Duration = Duration::from_secs(10);
    /// `Throttle Reasons`: the zone limits for heat. 2 is a current limit, which isn't heat.
    const THERMAL_REASON: u32 = 1;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// each zone's value of one counter, by instance name.
    fn values(counter: PDH_HCOUNTER) -> Option<Vec<(String, f64)>> {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: the first call sizes the buffer, the second fills one of that size.
        unsafe {
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) != PDH_MORE_DATA {
                return Some(Vec::new());
            }
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let items = buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, items) != 0 {
                return None;
            }
            Some(
                std::slice::from_raw_parts(items, count as usize)
                    .iter()
                    .map(|item| {
                        let mut len = 0;
                        while *item.szName.add(len) != 0 {
                            len += 1;
                        }
                        (String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len)), item.FmtValue.Anonymous.doubleValue)
                    })
                    .collect(),
            )
        }
    }

    pub fn watch(tx: UnboundedSender<Signal>) {
        let _ = std::thread::Builder::new().name("navia-thermal".into()).spawn(move || {
            let mut query: PDH_HQUERY = std::ptr::null_mut();
            let (mut limit, mut reasons): (PDH_HCOUNTER, PDH_HCOUNTER) = (std::ptr::null_mut(), std::ptr::null_mut());
            // SAFETY: a query and counters this thread owns, closed when it ends.
            unsafe {
                if PdhOpenQueryW(std::ptr::null(), 0, &mut query) != 0 {
                    return;
                }
                let added = PdhAddEnglishCounterW(query, wide("\\Thermal Zone Information(*)\\% Passive Limit").as_ptr(), 0, &mut limit) == 0
                    && PdhAddEnglishCounterW(query, wide("\\Thermal Zone Information(*)\\Throttle Reasons").as_ptr(), 0, &mut reasons) == 0;
                let mut sent = None;
                let mut zones_seen = 0;
                while added && PdhCollectQueryData(query) == 0 {
                    let (Some(limits), Some(why)) = (values(limit), values(reasons)) else { break };
                    if sent.is_none() {
                        zones_seen = limits.len();
                        eprintln!("navia: thermal zones {zones_seen} watched");
                    }
                    // limiting for heat, or limiting with no reason given, as older firmware does.
                    let hot = limits.iter().any(|(zone, limit)| {
                        let reason = why.iter().find(|(z, _)| z == zone).map_or(0, |(_, r)| *r as u32);
                        reason & THERMAL_REASON != 0 || (*limit < 100.0 && reason == 0)
                    });
                    if sent != Some(hot) {
                        sent = Some(hot);
                        if tx.unbounded_send(Signal::Zones(hot)).is_err() {
                            break;
                        }
                    }
                    if zones_seen == 0 {
                        break;
                    }
                    std::thread::sleep(POLL);
                }
                PdhCloseQuery(query);
            }
        });
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod imp {
    pub fn watch(_tx: futures::channel::mpsc::UnboundedSender<super::Signal>) {}
}
