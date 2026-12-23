//! Android Debug Bridge discovery and scoped operations.
use super::actions::run_direct_command;
use super::operations::{is_android_emulator_serial, validate_udid};
use super::{DeviceError, DevicePlatform};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

async fn run_adb(args: &[&str], timeout: Duration) -> Result<std::process::Output, String> {
    let program = super::android_env::find_android_sdk()
        .map(|s| s.adb.to_string_lossy().into_owned())
        .unwrap_or_else(|| "adb".to_owned());
    run_direct_command(&program, args, None, timeout).await
}
async fn run_emulator(args: &[&str], timeout: Duration) -> Result<std::process::Output, String> {
    let program = super::android_env::find_android_sdk()
        .and_then(|s| s.emulator)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "emulator".to_owned());
    run_direct_command(&program, args, None, timeout).await
}
const SHORT: Duration = Duration::from_secs(10);
pub(crate) fn valid_serial(serial: &str) -> bool {
    validate_udid(serial).is_ok()
        || (serial.starts_with('[') && validate_adb_address(serial).is_ok())
}

pub fn validate_adb_address(raw: &str) -> Result<String, DeviceError> {
    let s = raw.trim();
    let valid = (|| {
        if s.is_empty() || s.len() > 256 {
            return None;
        }
        let (host, port) = s.rsplit_once(':')?;
        if port.is_empty()
            || !port.bytes().all(|c| c.is_ascii_digit())
            || port.parse::<u16>().ok()? == 0
        {
            return None;
        }
        if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            ip.parse::<std::net::Ipv6Addr>().ok()?;
        } else if host.is_empty()
            || host.starts_with(['-', '.'])
            || host.contains("..")
            || !host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_'))
        {
            return None;
        }
        Some(())
    })()
    .is_some();
    if valid {
        Ok(s.to_owned())
    } else {
        Err(DeviceError::invalid_input("Invalid ADB address"))
    }
}

/// Validate a wireless ADB disconnect target: either `host:port` (IPv4/IPv6/hostname)
/// or an Android Wireless Debugging mDNS serial ending in `._adb-tls-connect._tcp`
/// (with optional trailing DNS root dot), strictly rejecting shell metacharacters or traversal.
pub fn validate_adb_disconnect_target(raw: &str) -> Result<String, DeviceError> {
    let s = raw.trim();
    if validate_adb_address(s).is_ok() || is_spaced_mdns_serial(s) {
        return Ok(s.to_owned());
    }
    let valid_mdns = (|| {
        if s.is_empty() || s.len() > 256 {
            return None;
        }
        let prefix = s
            .strip_suffix("._adb-tls-connect._tcp")
            .or_else(|| s.strip_suffix("._adb-tls-connect._tcp."))?;
        if prefix.is_empty()
            || prefix.starts_with(['-', '.'])
            || prefix.ends_with('.')
            || prefix.contains("..")
            || !prefix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        {
            return None;
        }
        Some(())
    })()
    .is_some();
    if valid_mdns {
        Ok(s.to_owned())
    } else {
        Err(DeviceError::invalid_input("Invalid ADB disconnect target"))
    }
}
pub fn validate_pairing_code(raw: &str) -> Result<(), DeviceError> {
    if (4..=12).contains(&raw.len()) && raw.bytes().all(|c| c.is_ascii_digit()) {
        Ok(())
    } else {
        Err(DeviceError::invalid_input("Invalid pairing code"))
    }
}
pub fn scrub_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_owned()
    } else {
        text.replace(secret, "[REDACTED]")
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdbPairResult {
    pub address: String,
    pub hint: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AdbConnectResult {
    pub address: String,
    pub duplicate_transport: bool,
}
fn command_error(op: &str, message: String) -> DeviceError {
    DeviceError::operation_failed(op, "command_failed", message, true)
}
fn output_text(out: &std::process::Output) -> String {
    format!(
        "{} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}
fn pair_args<'a>(address: &'a str, code: &'a str) -> [&'a str; 3] {
    ["pair", address, code]
}
fn pair_result(
    address: String,
    code: &str,
    result: Result<std::process::Output, String>,
) -> Result<AdbPairResult, DeviceError> {
    let out = result.map_err(|e| command_error("pair", scrub_secret(&e, code)))?;
    let text = output_text(&out);
    if !out.status.success()
        || text.to_ascii_lowercase().contains("failed")
        || text.to_ascii_lowercase().contains("error")
    {
        return Err(command_error("pair", scrub_secret(&text, code)));
    }
    Ok(AdbPairResult { address, hint: "Connect separately using IP:CONNECT_PORT from the main Wireless debugging screen, not the pairing port.".into() })
}
pub async fn adb_pair(address: &str, pairing_code: &str) -> Result<AdbPairResult, DeviceError> {
    let address = validate_adb_address(address)?;
    validate_pairing_code(pairing_code)?;
    let result = run_adb(&pair_args(&address, pairing_code), Duration::from_secs(20)).await;
    pair_result(address, pairing_code, result)
}
pub async fn adb_connect(address: &str) -> Result<AdbConnectResult, DeviceError> {
    let address = validate_adb_address(address)?;
    let out = run_adb(&["connect", &address], Duration::from_secs(15))
        .await
        .map_err(|e| command_error("connect", e))?;
    let text = output_text(&out);
    let lower = text.to_ascii_lowercase();
    if !out.status.success()
        || ["failed to connect", "cannot connect", "unable to connect"]
            .iter()
            .any(|s| lower.contains(s))
    {
        return Err(command_error("connect", text));
    }
    let duplicate_transport = list_adb_device_entries().await.is_some_and(|entries| {
        entries
            .iter()
            .any(|e| e.serial == address && e.duplicate_usb_tcp)
    });
    Ok(AdbConnectResult {
        address,
        duplicate_transport,
    })
}
pub async fn adb_disconnect(address: &str) -> Result<(), DeviceError> {
    let address = validate_adb_disconnect_target(address)?;
    let out = run_adb(&["disconnect", &address], Duration::from_secs(15))
        .await
        .map_err(|e| command_error("disconnect", e))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(command_error("disconnect", output_text(&out)))
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdbTransportKind {
    Usb,
    Tcp,
    Emulator,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdbDeviceState {
    Device,
    Offline,
    Unauthorized,
    Other(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbDeviceEntry {
    pub serial: String,
    pub state: AdbDeviceState,
    pub transport: AdbTransportKind,
    pub product: Option<String>,
    pub model: Option<String>,
    pub device: Option<String>,
    pub transport_id: Option<String>,
    pub hardware_serial: Option<String>,
    pub duplicate_usb_tcp: bool,
}
/// Every state word adb prints after a serial (`no` starts `no permissions ...`).
const ADB_STATES: &[&str] = &[
    "device",
    "offline",
    "unauthorized",
    "authorizing",
    "connecting",
    "recovery",
    "rescue",
    "sideload",
    "bootloader",
    "host",
    "detached",
    "no",
];

/// Splits an `adb devices` line before its state. Only a serial of the exact form [is_spaced_mdns_serial] may hold
/// a space; every other line splits at its first gap.
fn split_adb_serial(line: &str) -> Option<(&str, &str)> {
    let gaps = line.match_indices(char::is_whitespace).map(|(at, _)| at);
    for at in gaps {
        let (serial, rest) = (&line[..at], line[at..].trim_start());
        if rest
            .split_whitespace()
            .next()
            .is_some_and(|word| ADB_STATES.contains(&word))
            && is_spaced_mdns_serial(serial)
        {
            return Some((serial, rest));
        }
    }
    line.split_once(char::is_whitespace)
}

/// Whether `serial` is exactly an mDNS Wireless debugging name whose duplicate number adds a space:
/// `adb-<serial>-<id> (<n>)._adb-tls-connect._tcp`, with nothing in it a shell could read except that ` (<n>)`.
pub(crate) fn is_spaced_mdns_serial(serial: &str) -> bool {
    (|| {
        let name = serial
            .strip_suffix("._adb-tls-connect._tcp")?
            .strip_prefix("adb-")?;
        let (base, copy) = name.split_once(" (")?;
        let copy = copy.strip_suffix(')')?;
        let (usb, id) = base.rsplit_once('-')?;
        let word = |s: &str| {
            s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && !s.contains("..")
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        };
        (serial.len() <= 256
            && word(usb)
            && word(id)
            && (1..=3).contains(&copy.len())
            && copy.bytes().all(|c| c.is_ascii_digit()))
        .then_some(())
    })()
    .is_some()
}
pub fn parse_adb_devices_l(stdout: &str) -> Vec<AdbDeviceEntry> {
    stdout
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.starts_with("List of devices attached") || line.starts_with('*') {
                return None;
            }
            let (serial, rest) = split_adb_serial(line)?;
            let serial = serial.to_owned();
            let mut fields = rest.split_whitespace();
            let state = match fields.next()? {
                "device" => AdbDeviceState::Device,
                "offline" => AdbDeviceState::Offline,
                "unauthorized" => AdbDeviceState::Unauthorized,
                other => AdbDeviceState::Other(other.to_owned()),
            };
            let transport = if is_android_emulator_serial(&serial) {
                AdbTransportKind::Emulator
            } else if serial.contains(':') || serial.contains("._adb-tls-connect._tcp") {
                AdbTransportKind::Tcp
            } else {
                AdbTransportKind::Usb
            };
            let mut e = AdbDeviceEntry {
                serial,
                state,
                transport,
                product: None,
                model: None,
                device: None,
                transport_id: None,
                hardware_serial: None,
                duplicate_usb_tcp: false,
            };
            for field in fields {
                if let Some((key, value)) = field.split_once(':') {
                    match key {
                        "product" => e.product = Some(value.into()),
                        "model" => e.model = Some(value.into()),
                        "device" => e.device = Some(value.into()),
                        "transport_id" => e.transport_id = Some(value.into()),
                        _ => {}
                    }
                }
            }
            Some(e)
        })
        .collect()
}
pub fn mark_duplicate_usb_tcp(entries: &mut [AdbDeviceEntry]) {
    let mut groups: HashMap<String, (bool, bool)> = HashMap::new();
    for e in entries.iter().filter(|e| e.state == AdbDeviceState::Device) {
        if let Some(s) = e.hardware_serial.as_ref().filter(|s| !s.is_empty()) {
            let g = groups.entry(s.clone()).or_default();
            g.0 |= e.transport == AdbTransportKind::Usb;
            g.1 |= e.transport == AdbTransportKind::Tcp;
        }
    }
    for e in entries {
        e.duplicate_usb_tcp = e.state == AdbDeviceState::Device
            && e.hardware_serial
                .as_ref()
                .and_then(|s| groups.get(s))
                .is_some_and(|(u, t)| *u && *t);
    }
}
pub fn parse_getprop(stdout: &str) -> HashMap<String, String> {
    stdout
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (key, value) = line.strip_prefix('[')?.split_once("]: [")?;
            if key.contains(']') {
                return None;
            }
            Some((key.to_owned(), value.strip_suffix(']')?.to_owned()))
        })
        .collect()
}
pub(super) async fn props(serial: &str) -> HashMap<String, String> {
    if !valid_serial(serial) {
        return HashMap::new();
    }
    match run_adb(&["-s", serial, "shell", "getprop"], SHORT).await {
        Ok(out) if out.status.success() => parse_getprop(&String::from_utf8_lossy(&out.stdout)),
        _ => HashMap::new(),
    }
}
/// Whether a physical Android phone's adb serial is a USB transport: Wi-Fi ones are `ip:port` or an
/// mDNS Wireless debugging name (`adb-<serial>-<id>._adb-tls-connect._tcp`).
pub(crate) fn is_usb_serial(serial: &str) -> bool {
    !serial.contains(':') && !serial.contains("_adb-tls-connect")
}
/// adb's hardware serial (`ro.serialno`) for a connected transport, shared by its USB and Wi-Fi
/// serials; `None` when adb cannot read it.
pub async fn hardware_serial(serial: &str) -> Option<String> {
    props(serial)
        .await
        .remove("ro.serialno")
        .filter(|s| !s.trim().is_empty())
}
pub(crate) async fn avd_name(serial: &str) -> Option<String> {
    if !valid_serial(serial) {
        return None;
    }
    let out = run_adb(&["-s", serial, "emu", "avd", "name"], SHORT)
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .find(|s| !s.is_empty() && *s != "OK" && !s.starts_with("KO"))
        .map(str::to_owned)
}
/// `adb devices -l` read once; `None` when adb could not list.
pub(super) async fn read_adb_devices() -> Option<Vec<AdbDeviceEntry>> {
    let out = run_adb(&["devices", "-l"], SHORT).await.ok()?;
    out.status
        .success()
        .then(|| parse_adb_devices_l(&String::from_utf8_lossy(&out.stdout)))
}
pub async fn list_adb_device_entries() -> Option<Vec<AdbDeviceEntry>> {
    let mut entries = read_adb_devices().await?;
    for e in entries
        .iter_mut()
        .filter(|e| e.state == AdbDeviceState::Device)
    {
        e.hardware_serial = props(&e.serial).await.remove("ro.serialno");
    }
    mark_duplicate_usb_tcp(&mut entries);
    Some(entries)
}
/// What the person does about a phone that has not allowed USB debugging for this computer.
pub(super) fn unauthorized_note(serial: &str) -> String {
    format!(
        "Android device {serial} is unauthorized: unlock it and accept the \"Allow USB debugging\" prompt (or re-pair Wireless debugging)."
    )
}
/// Diagnostics for adb entries GOAT cannot use yet, so an unauthorized or offline phone shows
/// why it is missing instead of silently disappearing from the device list.
pub fn adb_state_notes(entries: &[AdbDeviceEntry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|e| match &e.state {
            AdbDeviceState::Device => None,
            AdbDeviceState::Unauthorized => Some(unauthorized_note(&e.serial)),
            AdbDeviceState::Offline => Some(format!(
                "Android device {} is offline: reconnect the cable or Wi-Fi debugging, then refresh.",
                e.serial
            )),
            AdbDeviceState::Other(state) => Some(format!(
                "Android device {} is not ready (adb state: {state}).",
                e.serial
            )),
        })
        .collect()
}
/// Notes for online phones whose Wireless debugging name holds a space and that the hub does not list
/// (`hub_lists`): it cuts such a name at the space, so it cannot show them.
pub(super) fn unstreamable_notes(
    entries: &[AdbDeviceEntry],
    hub_lists: impl Fn(&str) -> bool,
) -> Vec<String> {
    entries
        .iter()
        .filter(|e| {
            e.state == AdbDeviceState::Device
                && is_spaced_mdns_serial(&e.serial)
                && !hub_lists(&e.serial)
        })
        .map(|e| {
            format!(
                "Android device {} is connected, but its live view is not available because its Wireless debugging name has a duplicate number. Turn Wireless debugging off and on, or connect it by USB, then refresh.",
                e.serial
            )
        })
        .collect()
}
pub async fn list_avds() -> Result<Vec<String>, (Option<i32>, String)> {
    let out = run_emulator(&["-list-avds"], SHORT)
        .await
        .map_err(|e| (None, e))?;
    if !out.status.success() {
        return Err((out.status.code(), output_text(&out)));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}
pub async fn resolve_avd_serial(name: &str) -> Result<Option<String>, DeviceError> {
    let out = run_adb(&["devices"], SHORT)
        .await
        .map_err(|e| command_error("boot", e))?;
    if !out.status.success() {
        return Err(command_error("boot", output_text(&out)));
    }
    let entries = parse_adb_devices_l(&String::from_utf8_lossy(&out.stdout));
    let mut found = None;
    for e in entries
        .iter()
        .filter(|e| is_android_emulator_serial(&e.serial))
    {
        if avd_name(&e.serial).await.as_deref() == Some(name) {
            if found.is_some() {
                return Err(DeviceError::operation_failed(
                    "boot",
                    "ambiguous_avd",
                    format!("Multiple running emulators have AVD name {name}"),
                    false,
                ));
            }
            found = Some(e.serial.clone());
        }
    }
    Ok(found)
}
pub fn adb_devices_lists_serial(stdout: &str, serial: &str) -> bool {
    stdout
        .lines()
        .any(|line| line.split_whitespace().next() == Some(serial))
}

/// Whether adb lists `serial` online (state `device`).
pub(crate) async fn adb_lists_online(serial: &str) -> bool {
    run_adb(&["devices"], SHORT).await.is_ok_and(|out| {
        out.status.success()
            && parse_adb_devices_l(&String::from_utf8_lossy(&out.stdout))
                .iter()
                .any(|e| e.serial == serial && e.state == AdbDeviceState::Device)
    })
}

/// Bound on each step of the adb server check (connect, reply).
const ADB_SERVER_PROBE: Duration = Duration::from_millis(500);

/// Why the configured adb server cannot be used, worded so a person can act on it (#6553). `None` when an adb
/// server answers there or the port is free (adb's own error then tells more).
pub(crate) async fn adb_server_problem() -> Option<String> {
    match super::android_env::adb_server_addr() {
        Ok(addr) => adb_server_problem_at(&addr).await,
        Err(message) => Some(message),
    }
}

pub(crate) async fn adb_server_problem_at(addr: &str) -> Option<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let socket: std::net::SocketAddr = addr.parse().ok()?;
    let port = socket.port();
    let why = match tokio::time::timeout(ADB_SERVER_PROBE, tokio::net::TcpStream::connect(socket))
        .await
    {
        Ok(Ok(mut stream)) => {
            let answered = tokio::time::timeout(ADB_SERVER_PROBE, async {
                stream.write_all(b"000chost:version").await.ok()?;
                let mut status = [0u8; 4];
                stream.read_exact(&mut status).await.ok()?;
                Some(status == *b"OKAY")
            })
            .await;
            if matches!(answered, Ok(Some(true))) {
                return None;
            }
            "another program listens there and does not answer as an adb server".to_owned()
        }
        // Nothing answers: adb can start its server there unless the port cannot be bound.
        _ => match std::net::TcpListener::bind(socket) {
            Ok(_) => return None,
            Err(err) => super::emulator_port::bind_failure(&err),
        },
    };
    Some(format!(
        "The adb server port {port} ({addr}) cannot be used: {why}. Set ANDROID_ADB_SERVER_PORT to a free port in \
         the environment the GOAT host starts with (on Windows a User environment variable, then restart the GOAT 2 \
         host), or free port {port}."
    ))
}
pub async fn emulator_exited(serial: &str) -> bool {
    if !is_android_emulator_serial(serial) {
        return false;
    }
    run_adb(&["devices"], SHORT).await.is_ok_and(|out| {
        out.status.success()
            && !adb_devices_lists_serial(&String::from_utf8_lossy(&out.stdout), serial)
    })
}

/// How long [`kill_emulator`] waits for adb to stop listing the emulator after `emu kill`.
const EMU_KILL_EXIT_WAIT: Duration = Duration::from_secs(20);
const EMU_KILL_EXIT_POLL: Duration = Duration::from_millis(500);

/// Stops a running Android emulator with `adb -s <serial> emu kill` and waits, bounded by
/// [`EMU_KILL_EXIT_WAIT`], until adb no longer lists it. Only `emulator-<port>` serials are
/// accepted: a physical Android device is refused before adb runs.
pub async fn kill_emulator(serial: &str) -> Result<(), DeviceError> {
    if !is_android_emulator_serial(serial) {
        return Err(DeviceError::action_unavailable(
            "shutdown",
            DevicePlatform::Android,
            "unsupported",
        ));
    }
    // `emu kill` may exit non-zero once the console closes mid-reply; the exit wait decides.
    run_adb(&["-s", serial, "emu", "kill"], SHORT)
        .await
        .map_err(|message| command_error("shutdown", message))?;
    if wait_until(EMU_KILL_EXIT_WAIT, EMU_KILL_EXIT_POLL, || {
        emulator_exited(serial)
    })
    .await
    {
        Ok(())
    } else {
        Err(DeviceError::operation_failed(
            "shutdown",
            "timeout",
            "The Android emulator was still running after adb emu kill.",
            true,
        ))
    }
}

/// Polls `probe` every `every` until it returns true or `limit` has passed (probing once more at
/// the deadline). Returns whether the probe succeeded.
async fn wait_until<F, Fut>(limit: Duration, every: Duration, mut probe: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if probe().await {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return false;
        }
        tokio::time::sleep(every.min(deadline - now)).await;
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdbForwardEntry {
    pub serial: String,
    pub local: String,
    pub remote: String,
}
pub fn parse_adb_forwards(stdout: &str) -> Vec<AdbForwardEntry> {
    stdout
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let e = AdbForwardEntry {
                serial: f.next()?.into(),
                local: f.next()?.into(),
                remote: f.next()?.into(),
            };
            if f.next().is_some() { None } else { Some(e) }
        })
        .collect()
}
pub fn is_serve_emu_scrcpy_forward(remote: &str) -> bool {
    remote
        .strip_prefix("localabstract:scrcpy_")
        .is_some_and(|hex| {
            (1..=8).contains(&hex.len()) && hex.bytes().all(|b| b.is_ascii_hexdigit())
        })
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GoatOwnedForward {
    pub serial: String,
    pub local: String,
    pub remote: String,
}
fn goat_owned_forwards() -> &'static Mutex<HashMap<String, HashSet<GoatOwnedForward>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, HashSet<GoatOwnedForward>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}
/// Record an exact `(serial, local, remote)` ADB forward created directly by GOAT.
/// Only explicitly recorded GOAT-owned forwards are ever eligible for removal on idle cleanup.
pub fn record_goat_owned_forward(serial: &str, local: &str, remote: &str) {
    if !valid_serial(serial) || local.is_empty() || remote.is_empty() {
        return;
    }
    let mut map = goat_owned_forwards()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    map.entry(serial.to_owned())
        .or_default()
        .insert(GoatOwnedForward {
            serial: serial.to_owned(),
            local: local.to_owned(),
            remote: remote.to_owned(),
        });
}
/// Remove a previously recorded GOAT-owned forward from tracking.
pub fn untrack_goat_owned_forward(serial: &str, local: &str, remote: &str) {
    let mut map = goat_owned_forwards()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if let Some(set) = map.get_mut(serial) {
        set.remove(&GoatOwnedForward {
            serial: serial.to_owned(),
            local: local.to_owned(),
            remote: remote.to_owned(),
        });
        if set.is_empty() {
            map.remove(serial);
        }
    }
}
/// Snapshot the exact `(local, remote)` forwards explicitly owned by GOAT for `serial`.
pub fn owned_forwards_for_serial(serial: &str) -> HashSet<(String, String)> {
    goat_owned_forwards()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(serial)
        .map(|set| {
            set.iter()
                .map(|f| (f.local.clone(), f.remote.clone()))
                .collect()
        })
        .unwrap_or_default()
}
/// Intersect live `adb forward --list` entries against the exact `(serial, local, remote)` set
/// explicitly created by GOAT. Untracked forwards (independent scrcpy clients, Metro, or reused
/// ports with a different remote) are never selected.
pub fn select_verified_goat_forwards(
    entries: &[AdbForwardEntry],
    serial: &str,
    owned: &HashSet<(String, String)>,
) -> Vec<(String, String)> {
    entries
        .iter()
        .filter(|e| e.serial == serial && owned.contains(&(e.local.clone(), e.remote.clone())))
        .map(|e| (e.local.clone(), e.remote.clone()))
        .collect()
}
/// Clean up ONLY forwards explicitly created and recorded by GOAT for `serial`.
///
/// Fails closed (removes 0 forwards) for any untracked forwards, including forwards created
/// internally by `expo-device-hub` / `serve-emu` (which `serve-emu`'s `stopAll()` removes with its
/// own exact port record when the idle hub stops).
pub async fn cleanup_goat_owned_forwards(serial: &str) -> usize {
    let owned = owned_forwards_for_serial(serial);
    cleanup_goat_owned_forwards_set(serial, &owned).await
}
pub async fn cleanup_goat_owned_forwards_set(
    serial: &str,
    owned: &HashSet<(String, String)>,
) -> usize {
    if !valid_serial(serial) || owned.is_empty() {
        return 0;
    }
    let Ok(out) = run_adb(&["forward", "--list"], SHORT).await else {
        return 0;
    };
    if !out.status.success() {
        return 0;
    }
    let entries = parse_adb_forwards(&String::from_utf8_lossy(&out.stdout));
    let verified = select_verified_goat_forwards(&entries, serial, owned);
    let mut count = 0;
    for (local, remote) in verified {
        if run_adb(&["-s", serial, "forward", "--remove", &local], SHORT)
            .await
            .is_ok_and(|o| o.status.success())
        {
            untrack_goat_owned_forward(serial, &local, &remote);
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #6553: the refusal names the adb server port and why it cannot be used.
    #[tokio::test]
    async fn adb_server_check_names_the_port_and_why() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        async fn serve(reply: &'static [u8]) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap().to_string();
            tokio::spawn(async move {
                while let Ok((mut stream, _)) = listener.accept().await {
                    let mut request = [0u8; 16];
                    let _ = stream.read_exact(&mut request).await;
                    let _ = stream.write_all(reply).await;
                }
            });
            addr
        }
        let adb = serve(b"OKAY00040029").await;
        assert_eq!(
            adb_server_problem_at(&adb).await,
            None,
            "an adb server answers"
        );

        let other = serve(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        let port = other.rsplit_once(':').unwrap().1;
        let message = adb_server_problem_at(&other).await.expect("not adb");
        assert!(message.contains(&format!("port {port}")), "{message}");
        assert!(
            message.contains("does not answer as an adb server"),
            "{message}"
        );
        assert!(message.contains("ANDROID_ADB_SERVER_PORT"), "{message}");

        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let free_addr = free.local_addr().unwrap().to_string();
        drop(free);
        assert_eq!(
            adb_server_problem_at(&free_addr).await,
            None,
            "a free port: adb's own error tells more"
        );
    }

    #[tokio::test]
    async fn kill_emulator_refuses_physical_serials_before_running_adb() {
        for serial in [
            "R5CT12345AB",
            "192.168.1.20:5555",
            "emulator-",
            "emulator-55a4",
        ] {
            let err = kill_emulator(serial).await.unwrap_err();
            assert_eq!(
                (err.code, err.reason.as_str()),
                ("device_action_unavailable", "unsupported"),
                "{serial}"
            );
        }
    }

    #[tokio::test]
    async fn emulator_exit_wait_polls_until_gone_and_is_bounded() {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let exited = wait_until(Duration::from_secs(20), Duration::from_millis(5), || {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { n >= 3 }
        })
        .await;
        assert!(exited);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 4);

        let calls = std::sync::atomic::AtomicUsize::new(0);
        let started = tokio::time::Instant::now();
        let exited = wait_until(
            Duration::from_millis(200),
            Duration::from_millis(50),
            || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async { false }
            },
        )
        .await;
        assert!(!exited, "an emulator that never exits times out");
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(200), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(10), "bounded: {elapsed:?}");
        // Probes at 0, 50, 100, 150 and once more at the 200 ms deadline.
        assert!(calls.load(std::sync::atomic::Ordering::SeqCst) <= 6);
    }

    #[test]
    fn addresses_and_codes() {
        for s in ["host.local:123", "127.0.0.1:1", "[::1]:65535"] {
            assert!(validate_adb_address(s).is_ok(), "{s}");
        }
        for s in [
            "-host:1", ".host:1", "a..b:1", "a:0", "a:+1", "a:65536", "a:2;sh", "::1:99", "a b:1",
        ] {
            assert!(validate_adb_address(s).is_err(), "{s}");
        }
        for s in [
            "192.168.1.42:40123",
            "[::1]:5555",
            "adb-R5CT1234567-AbCdEf._adb-tls-connect._tcp",
            "adb-R5CT1234567-AbCdEf._adb-tls-connect._tcp.",
        ] {
            assert_eq!(validate_adb_disconnect_target(s).unwrap(), s, "{s}");
        }
        for s in [
            "",
            "._adb-tls-connect._tcp",
            "-bad._adb-tls-connect._tcp",
            "a..b._adb-tls-connect._tcp",
            "bad;sh._adb-tls-connect._tcp",
            "bad/path._adb-tls-connect._tcp",
            "bad space._adb-tls-connect._tcp",
            "plain-usb-serial",
        ] {
            assert!(validate_adb_disconnect_target(s).is_err(), "{s}");
        }
        assert!(validate_pairing_code("1234").is_ok());
        assert!(validate_pairing_code("123").is_err());
        assert!(validate_pairing_code("123a").is_err());
        assert_eq!(
            scrub_secret("1234 and 1234", "1234"),
            "[REDACTED] and [REDACTED]"
        );
        assert_eq!(pair_args("host:22", "1234"), ["pair", "host:22", "1234"]);
        assert!(!format!("{:?}", pair_args("host:22", "1234")).contains("5555"));
        let err = pair_result("host:22".into(), "1234", Err("failure 1234".into())).unwrap_err();
        assert!(!err.message.contains("1234"));
    }
    #[test]
    fn discovery_and_forwards() {
        let notes = adb_state_notes(&parse_adb_devices_l(
            "List of devices attached\nR5CT1 unauthorized usb:1\n10.0.0.2:5555 offline\nok device\nweird recovery\n",
        ));
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(
            notes[0].contains("R5CT1 is unauthorized") && notes[0].contains("Allow USB debugging")
        );
        assert!(notes[1].contains("10.0.0.2:5555 is offline"));
        assert!(notes[2].contains("adb state: recovery"));
        let mut entries = parse_adb_devices_l(
            "List of devices attached\n* daemon started\nusb device product:p model:m device:d transport_id:2\n1.2.3.4:88 device\nemulator-5554 offline\nother unauthorized\n",
        );
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].model.as_deref(), Some("m"));
        assert_eq!(entries[2].transport, AdbTransportKind::Emulator);
        entries[0].hardware_serial = Some("same".into());
        entries[1].hardware_serial = Some("same".into());
        mark_duplicate_usb_tcp(&mut entries);
        assert!(entries[0].duplicate_usb_tcp && entries[1].duplicate_usb_tcp);
        assert_eq!(entries.len(), 4);
        assert!(adb_devices_lists_serial(
            "emulator-5554 offline\n",
            "emulator-5554"
        ));
        assert!(adb_devices_lists_serial(
            "emulator-5554 unauthorized\n",
            "emulator-5554"
        ));
        assert!(!adb_devices_lists_serial(
            "emulator-55540 device",
            "emulator-5554"
        ));
        let forwards = parse_adb_forwards(
            "s tcp:8081 tcp:8081\ns tcp:123 localabstract:scrcpy_ab\ns tcp:124 localabstract:scrcpy_ff\nt tcp:125 localabstract:scrcpy_ab\n",
        );
        let owned = HashSet::from([("tcp:124".into(), "localabstract:scrcpy_ff".into())]);
        assert_eq!(
            select_verified_goat_forwards(&forwards, "s", &owned),
            vec![("tcp:124".into(), "localabstract:scrcpy_ff".into())]
        );
        assert!(!is_serve_emu_scrcpy_forward(
            "localabstract:scrcpy_abcdefgh0"
        ));
        assert_eq!(
            parse_getprop("[ro.foo]: [hello world]\ninvalid")
                .get("ro.foo")
                .unwrap(),
            "hello world"
        );
    }
    #[tokio::test]
    async fn untracked_or_reused_forwards_fail_closed() {
        let entries = parse_adb_forwards(
            "s tcp:1 localabstract:scrcpy_ff\ns tcp:2 localabstract:scrcpy_reused\ns tcp:8081 tcp:8081\n",
        );
        // Independent scrcpy forward `tcp:1` is untracked -> never selected.
        // Reused port `tcp:2` now points at `scrcpy_reused` instead of `scrcpy_old` -> never selected.
        let owned = HashSet::from([("tcp:2".into(), "localabstract:scrcpy_old".into())]);
        assert!(select_verified_goat_forwards(&entries, "s", &owned).is_empty());
        // Empty owned set fails closed immediately without touching adb.
        assert_eq!(
            cleanup_goat_owned_forwards_set("s", &HashSet::new()).await,
            0
        );
        // Recording and untracking roundtrip.
        let test_serial = "emulator-99999";
        record_goat_owned_forward(test_serial, "tcp:4444", "localabstract:scrcpy_ab");
        assert!(
            owned_forwards_for_serial(test_serial)
                .contains(&("tcp:4444".into(), "localabstract:scrcpy_ab".into()))
        );
        untrack_goat_owned_forward(test_serial, "tcp:4444", "localabstract:scrcpy_ab");
        assert!(owned_forwards_for_serial(test_serial).is_empty());
    }
}
