//! Starts a program on Windows in a container of its own, with host lists enforced by the system.
//!
//! The container (an AppContainer) gets no network capability, so Windows refuses every connection the
//! program makes to the internet, to the local network and to other programs on this computer. That needs no
//! elevation. It has one gap: a UDP datagram to a server on this same computer arrives when it is sent from a port
//! that a program outside used with that server shortly before. Only filters that need elevation can close it.
//! The way out is the egress proxy ([crate::egress_proxy]): it runs in this process, outside the
//! container, and its listener is opened while this process acts with a token of the container. Windows lets a
//! container talk to itself, so the program reaches that listener, and nobody else does.
//!
//! This process stays as the parent and holds the only handle to the job the program runs in. When it ends, for
//! whatever reason, everything the program started ends too.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::{size_of, size_of_val};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND,
    ERROR_NO_MORE_ITEMS, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, ERROR_WRITE_PROTECT, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile,
};
use windows_sys::Win32::Security::{
    EqualSid, FreeSid, GetTokenInformation, ImpersonateLoggedOnUser, PSID, RevertToSelf,
    SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES, SecurityImpersonation,
    TOKEN_APPCONTAINER_INFORMATION, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_GROUPS,
    TOKEN_IMPERSONATE, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TokenAppContainerSid,
    TokenCapabilities, TokenImpersonationLevel, TokenIsAppContainer,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_APPEND_DATA, FILE_DELETE_CHILD, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_EXECUTE,
    FILE_GENERIC_READ, FILE_READ_DATA, FILE_WRITE_DATA, WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, RegCloseKey, RegEnumValueW,
    RegOpenKeyExW,
};
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetCurrentThread, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, OpenProcessToken, OpenThreadToken,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, PROCESS_SYNCHRONIZE,
    ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use crate::credentials::is_sensitive_credential_env_key;
use crate::egress_fence::{is_no_proxy_env_key, is_proxy_env_key};
use crate::egress_proxy::{EgressRules, ProxyServer, ProxyToken, bind_loopback_pair, fill_random};
use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy, windows_drive_path};
use crate::windows::{
    WindowsSandboxPlan, build_windows_env_block, build_windows_plan, scrub_windows_environment,
};
use crate::windows_acl::{Sid, apply, lets_all_containers, wide};
use crate::windows_runtime::{WindowsJobGuard, create_job, own};
use crate::workspace_protect::{contains, real_root};

const STAGE: &str = "windows_container";
/// Every container name starts so. The number of the launcher's process follows.
const NAME_PREFIX: &str = "goat2.sandbox.";
/// How long connections may finish after the program ended, as on macOS and Linux.
const DRAIN: Duration = Duration::from_secs(1);
/// How long a connection that must not arrive gets. On loopback one that may takes well below a millisecond.
const PROBE: Duration = Duration::from_millis(100);
/// "The access permissions of the socket forbid it": what the system answers a container without the capability.
const REFUSED_BY_THE_SYSTEM: i32 = 10013;
const NO_ROUTE: [i32; 2] = [10051, 10065];

#[link(name = "kernelbase", kind = "raw-dylib")]
unsafe extern "system" {
    /// Documented in securityappcontainer.h, missing in windows-sys.
    fn CreateAppContainerToken(
        token: HANDLE,
        capabilities: *const SECURITY_CAPABILITIES,
        made: *mut HANDLE,
    ) -> windows_sys::core::BOOL;
}

fn failed(detail: impl Into<String>) -> SandboxError {
    SandboxError::EnforcementFailed {
        stage: STAGE,
        detail: detail.into(),
    }
}

fn os_failed(what: &str) -> SandboxError {
    let error = io::Error::last_os_error();
    failed(format!("{what}: {error}"))
}

/// What the system enforces for "policy". A host list means no network at all, and a proxy beside it.
fn enforced(policy: &SandboxPolicy) -> Result<SandboxPolicy, SandboxError> {
    policy.validate()?;
    let mut policy = policy.clone();
    crate::windows_paths::skip_locked_grants(&mut policy);
    let policy = &policy;
    match policy.network {
        NetworkPolicy::Deny => Ok(policy.clone()),
        NetworkPolicy::Allowlist { .. } => Ok(SandboxPolicy {
            network: NetworkPolicy::Deny,
            ..policy.clone()
        }),
        // The planner says why it cannot do the others.
        NetworkPolicy::LoopbackOnly { .. } | NetworkPolicy::ProxyOnly { .. } => {
            build_windows_plan(policy).map(|_| policy.clone())
        }
    }
}

/// Check everything about a launch that needs no change to this computer.
pub fn check_windows_launch(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    let enforced = enforced(policy)?;
    if !enforced.allow_exec {
        return Err(failed(
            "a policy without \"allow_exec\" cannot start a program",
        ));
    }
    refuse_other_places(&enforced)?;
    refuse_masked_grants(&enforced, &build_windows_plan(&enforced)?)?;
    if matches!(policy.network, NetworkPolicy::Allowlist { .. }) {
        EgressRules::from_policy(&policy.network)?;
    }
    Ok(())
}

/// Permissions are set on files of this computer. A path of another system would name a different one, and a
/// share has permissions that are not ours.
fn refuse_other_places(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    let paths = policy.read_paths.iter().chain(&policy.write_paths);
    for path in paths.chain(&policy.masked_paths).chain(&policy.working_dir) {
        let real = real_root(path)?;
        let plain = real
            .to_str()
            .is_some_and(|raw| windows_drive_path(raw) == Some(raw));
        if !plain {
            return Err(failed(format!(
                "{path:?} is not a path on a drive of this computer"
            )));
        }
    }
    Ok(())
}

/// Windows cannot take a path out of a folder that was granted, so such a policy does not start.
fn refuse_masked_grants(
    policy: &SandboxPolicy,
    plan: &WindowsSandboxPlan,
) -> Result<(), SandboxError> {
    for masked in policy.masked_paths.iter().chain(&plan.credential_masks) {
        let masked = real_root(masked)?;
        for granted in policy.read_paths.iter().chain(&policy.write_paths) {
            let real = real_root(granted)?;
            if contains(&real, &masked) || contains(&masked, &real) {
                return Err(failed(format!(
                    "the program may use {granted:?} and must not see {masked:?}, and one holds the other"
                )));
            }
        }
    }
    Ok(())
}

/// Start "program" under "policy", wait for it and answer its exit code. Once for each process: the proxy's
/// threads end with it.
pub fn run_windows_launch(
    policy: &SandboxPolicy,
    program: &Path,
    args: &[OsString],
) -> Result<u32, SandboxError> {
    check_windows_launch(policy)?;
    let program = checked_program(program)?;
    let enforced = enforced(policy)?;
    if enforced.mask_credentials {
        refuse_stored_credentials(&stored_variables()?)?;
    }
    let limits = build_windows_plan(&enforced)?.job_limits;

    sweep_left_containers();
    let container = Container::create()?;
    let bare = container.token(&[])?;
    refuse_open_masks(&enforced, &bare)?;
    let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| failed(format!("cannot open a port for the check: {error}")))?;
    prove_no_network(&bare, &server)?;
    drop(server);
    let readable = |path: &Path| bare.act(|| can_read(path)).unwrap_or(false);
    let changeable = |path: &Path| open_to_containers(&bare, path, &CHANGES);
    let capabilities = apply(&enforced, readable, changeable)?;

    // Windows opens the program's file with the rights of the launcher, so this has to be asked.
    if !container.token(&capabilities)?.act(|| can_read(&program))? {
        return Err(failed(format!(
            "{program:?} is not in the policy's read_paths"
        )));
    }
    let inherited: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let mut environment = scrub_windows_environment(&enforced, &inherited)?.effective_env;
    // Another proxy is out of reach, and an exception from ours would only fail.
    environment.retain(|key, _| !is_proxy_env_key(key) && !is_no_proxy_env_key(key));
    // Windows needs the first to start a container and sets it to the container's own folder. Sockets need the second.
    for key in ["LOCALAPPDATA", "SystemRoot"] {
        if !environment
            .keys()
            .any(|known| known.eq_ignore_ascii_case(key))
        {
            let value = std::env::var(key).map_err(|_| failed(format!("{key} is not set")))?;
            environment.insert(key.to_owned(), value);
        }
    }

    let proxy = match policy.network {
        NetworkPolicy::Allowlist { .. } => {
            let token = ProxyToken::random()?;
            let server =
                ProxyServer::new(EgressRules::from_policy(&policy.network)?, token.clone());
            let url = token.url(serve(&server, &bare)?);
            for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
                environment.insert(key.to_owned(), url.clone());
            }
            Some(server)
        }
        _ => None,
    };

    let job = create_job(&limits)?;
    let folder = match &policy.working_dir {
        Some(folder) => real_root(folder)?,
        None => std::env::current_dir()
            .map_err(|error| failed(format!("no working folder: {error}")))?,
    };
    let started = Suspended::create(
        &container,
        &capabilities,
        &job,
        &command_line(&program, args)?,
        &program,
        &folder,
        &build_windows_env_block(&environment),
    )?;
    started.verify(&container, &capabilities, &job)?;
    let code = started.resume_and_wait()?;
    if let Some(server) = proxy {
        server.revoke();
        let until = Instant::now() + DRAIN;
        std::thread::sleep(Duration::from_millis(20));
        while server.active() > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    // The rest of the tree goes before the container's folder does.
    drop(job);
    Ok(code)
}

/// Every container can read some folders, whatever a policy says. One that has to stay hidden must not be among them.
fn refuse_open_masks(policy: &SandboxPolicy, bare: &ContainerToken) -> Result<(), SandboxError> {
    let plan = build_windows_plan(policy)?;
    for masked in policy.masked_paths.iter().chain(&plan.credential_masks) {
        if open_to_containers(bare, masked, &[FILE_READ_DATA, FILE_WRITE_DATA])? {
            return Err(failed(format!(
                "the program must not see {masked:?}, and its permissions open it to every container"
            )));
        }
    }
    Ok(())
}

/// The names of the variables Windows keeps for this user and this computer. A container can read them in the
/// registry, whatever its own environment holds.
fn stored_variables() -> Result<Vec<String>, SandboxError> {
    let places = [
        (HKEY_CURRENT_USER, "Environment"),
        (HKEY_CURRENT_USER, "Volatile Environment"),
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    ];
    let unread = |code: u32| {
        let error = io::Error::from_raw_os_error(code.cast_signed());
        failed(format!("cannot look at the stored environment: {error}"))
    };
    let mut names = Vec::new();
    for (root, place) in places {
        let mut key = null_mut();
        // SAFETY: a fixed root, a NUL-terminated name and an out pointer.
        match unsafe {
            RegOpenKeyExW(
                root,
                wide(place.as_ref()).as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut key,
            )
        } {
            ERROR_SUCCESS => {}
            ERROR_FILE_NOT_FOUND => continue,
            code => return Err(unread(code)),
        }
        // The longest name a value can have, and its NUL.
        let mut name = vec![0u16; 16_384];
        for index in 0.. {
            let mut length = name.len() as u32;
            // SAFETY: an open key and a buffer of "length" units. No data is asked for.
            let code = unsafe {
                RegEnumValueW(
                    key,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    null(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            match code {
                ERROR_SUCCESS => names.push(String::from_utf16_lossy(&name[..length as usize])),
                ERROR_NO_MORE_ITEMS => break,
                code => {
                    // SAFETY: opened above and closed once.
                    unsafe { RegCloseKey(key) };
                    return Err(unread(code));
                }
            }
        }
        // SAFETY: as above.
        unsafe { RegCloseKey(key) };
    }
    Ok(names)
}

fn refuse_stored_credentials(names: &[String]) -> Result<(), SandboxError> {
    let mut secret: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| is_sensitive_credential_env_key(name))
        .collect();
    if secret.is_empty() {
        return Ok(());
    }
    secret.sort_unstable();
    secret.dedup();
    Err(failed(format!(
        "Windows stores the variables {} for this user or computer, and the program could read them there. \
         Remove them from the stored environment first",
        secret.join(", ")
    )))
}

/// Batch files are run by cmd.exe, which reads quotes in its own way, so they have to be given to it openly.
fn checked_program(program: &Path) -> Result<PathBuf, SandboxError> {
    let raw = program
        .to_str()
        .ok_or_else(|| failed("the program's path must be valid UTF-8"))?;
    crate::windows_paths::validate_windows_file_link_target("program", raw)?;
    let is_program = program
        .extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("exe") || kind.eq_ignore_ascii_case("com"));
    if !program.is_absolute() || !is_program || !program.is_file() {
        return Err(failed(format!(
            "{program:?} is not the full path of an .exe file"
        )));
    }
    real_root(program)
}

/// The command line that C programs and Rust take apart into the same arguments. Only what needs quotes gets them,
/// because cmd.exe reads its own options and commands only without.
fn command_line(program: &Path, args: &[OsString]) -> Result<Vec<u16>, SandboxError> {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    let mut line = Vec::new();
    for arg in std::iter::once(program.as_os_str()).chain(args.iter().map(OsString::as_os_str)) {
        let first = line.is_empty();
        if !first {
            line.push(u16::from(b' '));
        }
        let blank = |unit: u16| unit == u16::from(b' ') || unit == u16::from(b'\t');
        let quoted = first || arg.is_empty() || arg.encode_wide().any(blank);
        if quoted {
            line.push(QUOTE);
        }
        let mut backslashes = 0;
        for unit in arg.encode_wide() {
            match unit {
                0 => return Err(failed("an argument holds a NUL")),
                BACKSLASH => backslashes += 1,
                QUOTE => {
                    line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
                    backslashes = 0;
                }
                _ => backslashes = 0,
            }
            line.push(unit);
        }
        if quoted {
            line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
            line.push(QUOTE);
        }
    }
    line.push(0);
    Ok(line)
}
/// A container that exists as long as this value. Windows starts nothing in one that is not registered.
struct Container {
    name: Vec<u16>,
    sid: PSID,
}

impl Container {
    fn create() -> Result<Self, SandboxError> {
        // New for every launch, so that two launches never share one.
        let mut mark = [0; 8];
        fill_random(&mut mark).map_err(|error| failed(format!("no random name: {error}")))?;
        let mark = u64::from_le_bytes(mark);
        let name = wide(format!("{NAME_PREFIX}{}.{mark:016x}", std::process::id()).as_ref());
        let mut sid = null_mut();
        // SAFETY: NUL-terminated names, no capabilities and an out pointer.
        let code = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                name.as_ptr(),
                name.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if code < 0 || sid.is_null() {
            return Err(failed(format!(
                "Windows cannot make a container: {code:#x}"
            )));
        }
        Ok(Self { name, sid })
    }

    fn with_capabilities<T>(
        &self,
        capabilities: &[Sid],
        body: impl FnOnce(&SECURITY_CAPABILITIES) -> T,
    ) -> T {
        let mut list: Vec<SID_AND_ATTRIBUTES> = capabilities
            .iter()
            .map(|sid| SID_AND_ATTRIBUTES {
                Sid: sid.as_ptr(),
                Attributes: SE_GROUP_ENABLED.cast_unsigned(),
            })
            .collect();
        body(&SECURITY_CAPABILITIES {
            AppContainerSid: self.sid,
            Capabilities: if list.is_empty() {
                null_mut()
            } else {
                list.as_mut_ptr()
            },
            CapabilityCount: list.len() as u32,
            Reserved: 0,
        })
    }

    /// This process's token, moved into the container.
    fn token(&self, capabilities: &[Sid]) -> Result<ContainerToken, SandboxError> {
        let mut mine = null_mut();
        let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE | TOKEN_ASSIGN_PRIMARY;
        // SAFETY: the pseudo handle of this process and an out pointer.
        if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut mine) } == 0 {
            return Err(os_failed("cannot open the launcher's token"));
        }
        let mine = own(mine, STAGE)?;
        let mut made = null_mut();
        // SAFETY: a live token, capabilities that live through the call and an out pointer.
        let done = self.with_capabilities(capabilities, |list| unsafe {
            CreateAppContainerToken(mine.as_raw_handle(), list, &mut made)
        });
        if done == 0 {
            return Err(os_failed("cannot make a token of the container"));
        }
        Ok(ContainerToken(own(made, STAGE)?))
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // SAFETY: a name and a SID that Windows gave us, freed once.
        unsafe {
            DeleteAppContainerProfile(self.name.as_ptr());
            FreeSid(self.sid);
        }
    }
}

struct ContainerToken(OwnedHandle);

impl ContainerToken {
    /// Run "body" on this thread with the rights of the container.
    fn act<T>(&self, body: impl FnOnce() -> T) -> Result<T, SandboxError> {
        struct Back;
        impl Drop for Back {
            fn drop(&mut self) {
                // SAFETY: no arguments. Going on with the wrong rights is never right.
                if unsafe { RevertToSelf() } == 0 {
                    std::process::abort();
                }
            }
        }
        // SAFETY: a live token.
        if unsafe { ImpersonateLoggedOnUser(self.0.as_raw_handle()) } == 0 {
            return Err(os_failed("cannot act as the container"));
        }
        let _back = Back;
        let mut token = null_mut();
        // SAFETY: the pseudo handle of this thread and an out pointer.
        if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) } == 0 {
            return Err(os_failed("cannot open the thread's token"));
        }
        let token = own(token, STAGE)?;
        // Windows can lower an impersonation without an error. The system would then not take it for the container.
        if token_number(&token, TokenImpersonationLevel)? < SecurityImpersonation.cast_unsigned()
            || token_number(&token, TokenIsAppContainer)? == 0
        {
            return Err(failed(
                "Windows does not let the launcher act as the container",
            ));
        }
        Ok(body())
    }
}

/// A token's answer in a buffer that is aligned for its structures.
fn token_information(
    token: &OwnedHandle,
    class: TOKEN_INFORMATION_CLASS,
) -> Result<Vec<u64>, SandboxError> {
    let mut size = 0;
    // SAFETY: asks for the size only.
    unsafe { GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut size) };
    let mut buffer = vec![0u64; (size as usize).div_ceil(8).max(1)];
    let room = size_of_val(buffer.as_slice()) as u32;
    // SAFETY: a buffer of "room" bytes.
    let done = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            buffer.as_mut_ptr().cast(),
            room,
            &mut size,
        )
    };
    if done == 0 {
        return Err(os_failed("cannot read a token"));
    }
    Ok(buffer)
}

fn token_number(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> Result<u32, SandboxError> {
    Ok(token_information(token, class)?
        .first()
        .map_or(0, |first| *first as u32))
}

/// The rights to change a file or folder, to move it, and to change what is in it or who may do so.
const CHANGES: [u32; 6] = [
    FILE_WRITE_DATA,
    FILE_APPEND_DATA,
    FILE_DELETE_CHILD,
    DELETE,
    WRITE_DAC,
    WRITE_OWNER,
];

/// Whether this thread can read, list and run "path".
fn can_read(path: &Path) -> bool {
    open(path, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE).is_ok()
}

/// Whether every container has one of "rights" on "path", whatever a policy says.
fn open_to_containers(
    bare: &ContainerToken,
    path: &Path,
    rights: &[u32],
) -> Result<bool, SandboxError> {
    let all = rights.iter().fold(0, |all, right| all | right);
    let tried = bare.act(|| rights.iter().any(|right| !is_closed(path, *right)))?;
    Ok(tried || lets_all_containers(path, all))
}

/// Whether the system says that this thread may not do this to "path", that nobody may, or that there is nothing.
/// Any other error, such as a file that somebody holds open, says nothing about rights.
fn is_closed(path: &Path, right: u32) -> bool {
    let closed = [
        ERROR_ACCESS_DENIED,
        ERROR_FILE_NOT_FOUND,
        ERROR_PATH_NOT_FOUND,
        ERROR_WRITE_PROTECT,
    ];
    let code = open(path, right)
        .err()
        .and_then(|error| error.raw_os_error());
    code.is_some_and(|code| closed.contains(&code.cast_unsigned()))
}

fn open(path: &Path, rights: u32) -> io::Result<File> {
    let mut options = File::options();
    options.access_mode(rights);
    options.custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    options.open(path)
}

/// Open the proxy's listener inside the container, serve it from here and answer its port.
fn serve(server: &Arc<ProxyServer>, container: &ContainerToken) -> Result<u16, SandboxError> {
    let listeners = container
        .act(bind_loopback_pair)?
        .map_err(|error| failed(format!("cannot open the proxy's port: {error}")))?;
    let port = listeners
        .first()
        .and_then(|listener| listener.local_addr().ok())
        .ok_or_else(|| failed("the proxy has no port"))?
        .port();
    for listener in listeners {
        let server = Arc::clone(server);
        std::thread::Builder::new()
            .name("egress-proxy-accept".to_owned())
            .spawn(move || server.serve(&listener))
            .map_err(|error| failed(format!("cannot serve the proxy: {error}")))?;
    }
    Ok(port)
}

/// Try to get out with the rights of the container before the program can. "own" is a server of this process
/// that a container must not reach. The rules that keep a container in belong to a service of Windows, so they
/// are not taken for granted.
fn prove_no_network(container: &ContainerToken, own: &TcpListener) -> Result<(), SandboxError> {
    let address = own
        .local_addr()
        .map_err(|error| failed(format!("the check has no port: {error}")))?;
    let local = container.act(|| TcpStream::connect_timeout(&address, PROBE))?;
    if local.is_ok() {
        return Err(failed(
            "the container can reach other programs on this computer",
        ));
    }
    // Silence only means something when the server answers others.
    TcpStream::connect_timeout(&address, Duration::from_secs(5))
        .map_err(|error| failed(format!("cannot reach the launcher's own port: {error}")))?;
    // Addresses for documentation, which nobody answers. The system has to say no by itself.
    let outside = [
        SocketAddr::from((Ipv4Addr::new(192, 0, 2, 1), 443)),
        SocketAddr::from((Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1), 443)),
    ];
    for address in outside {
        let tried =
            container.act(|| TcpStream::connect_timeout(&address, Duration::from_secs(1)))?;
        let code = tried.err().and_then(|error| error.raw_os_error());
        if !code.is_some_and(|code| code == REFUSED_BY_THE_SYSTEM || NO_ROUTE.contains(&code)) {
            return Err(failed(format!(
                "Windows does not keep the container from the network (code {code:?}); is the Windows firewall service running?"
            )));
        }
    }
    Ok(())
}

/// Handles the program gets, as copies it can inherit.
fn inheritable(handle: HANDLE) -> Result<Option<OwnedHandle>, SandboxError> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Ok(None);
    }
    let mut copy = null_mut();
    // SAFETY: pseudo handles of this process, a handle it holds and an out pointer.
    let done = unsafe {
        let me = GetCurrentProcess();
        DuplicateHandle(me, handle, me, &mut copy, 0, 1, DUPLICATE_SAME_ACCESS)
    };
    if done == 0 {
        return Err(os_failed("cannot hand over the output"));
    }
    own(copy, STAGE).map(Some)
}

/// A desktop belongs to the launcher's current station. An invisible service
/// or SSH station inherits its existing desktop and gets no interactive handles.
struct Desktop {
    handle: windows_sys::Win32::System::StationsAndDesktops::HDESK,
    path: Vec<u16>,
}

impl Desktop {
    fn create() -> Result<Option<Self>, SandboxError> {
        use windows_sys::Win32::System::StationsAndDesktops::{
            CreateDesktopW, DESKTOP_CREATEWINDOW, GetProcessWindowStation,
            GetUserObjectInformationW, UOI_FLAGS, UOI_NAME, USEROBJECTFLAGS,
        };
        // SAFETY: The process owns the borrowed station handle. Both buffers
        // are writable for the byte lengths passed to the system.
        unsafe {
            let station = GetProcessWindowStation();
            if station.is_null() {
                return Ok(None);
            }
            let mut flags = USEROBJECTFLAGS::default();
            let mut needed = 0;
            if GetUserObjectInformationW(
                station,
                UOI_FLAGS,
                (&raw mut flags).cast(),
                size_of_val(&flags) as u32,
                &mut needed,
            ) == 0
            {
                return Err(os_failed("cannot query window station"));
            }
            if flags.dwFlags & 1 == 0 {
                return Ok(None);
            } // WSF_VISIBLE
            let mut buffer = [0u16; 256];
            if GetUserObjectInformationW(
                station,
                UOI_NAME,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer) as u32,
                &mut needed,
            ) == 0
            {
                return Err(os_failed("cannot name window station"));
            }
            let end = buffer
                .iter()
                .position(|n| *n == 0)
                .ok_or_else(|| failed("invalid window station name"))?;
            let station = String::from_utf16(&buffer[..end])
                .map_err(|_| failed("invalid window station name"))?;
            let mut nonce = [0; 16];
            crate::egress_proxy::fill_random(&mut nonce)
                .map_err(|_| failed("cannot name private desktop"))?;
            let name = format!("goat-{:032x}", u128::from_le_bytes(nonce));
            let path = crate::windows_paths::desktop_path(Some(&station), &name)
                .ok_or_else(|| failed("empty window station name"))?;
            let handle = CreateDesktopW(
                wide(OsStr::new(&name)).as_ptr(),
                null(),
                null(),
                0,
                DESKTOP_CREATEWINDOW,
                null(),
            );
            if handle.is_null() {
                return Err(os_failed("cannot create private desktop"));
            }
            Ok(Some(Self {
                handle,
                path: wide(OsStr::new(&path)),
            }))
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: the desktop is owned until the child has exited.
        unsafe { windows_sys::Win32::System::StationsAndDesktops::CloseDesktop(self.handle) };
    }
}

/// The program before its first instruction. Dropped without a start, it ends.
struct Suspended {
    _desktop: Option<Desktop>,
    process: OwnedHandle,
    thread: OwnedHandle,
}

impl Suspended {
    fn create(
        container: &Container,
        capabilities: &[Sid],
        job: &WindowsJobGuard,
        line: &[u16],
        program: &Path,
        folder: &Path,
        environment: &[u16],
    ) -> Result<Self, SandboxError> {
        let nothing =
            File::open("NUL").map_err(|error| failed(format!("cannot open NUL: {error}")))?;
        let input = inheritable(nothing.as_raw_handle())?;
        // SAFETY: plain calls. What they answer stays with this process.
        let (output, error) = unsafe {
            (
                GetStdHandle(STD_OUTPUT_HANDLE),
                GetStdHandle(STD_ERROR_HANDLE),
            )
        };
        let (output, error) = (inheritable(output)?, inheritable(error)?);
        let raw = |handle: &Option<OwnedHandle>| {
            handle.as_ref().map_or(null_mut(), |h| h.as_raw_handle())
        };
        let handles: Vec<HANDLE> = [&input, &output, &error]
            .into_iter()
            .map(raw)
            .filter(|handle| !handle.is_null())
            .collect();
        let jobs = [job.raw()];
        let mut line = line.to_vec();
        let program = wide(program.as_os_str());
        let folder = wide(folder.as_os_str());

        container.with_capabilities(capabilities, |list| {
            let mut attributes = Attributes::new(3)?;
            attributes.set(
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                std::ptr::from_ref(list).cast(),
                size_of_val(list),
            )?;
            attributes.set(
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(handles.as_slice()),
            )?;
            attributes.set(
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                jobs.as_ptr().cast(),
                size_of_val(&jobs),
            )?;
            // SAFETY: all zeroes is a valid value of these plain structs.
            let (mut start, mut made): (STARTUPINFOEXW, PROCESS_INFORMATION) =
                unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
            let mut desktop = Desktop::create()?;
            if let Some(desk) = desktop.as_mut() {
                start.StartupInfo.lpDesktop = desk.path.as_mut_ptr();
            }
            start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            start.StartupInfo.hStdInput = raw(&input);
            start.StartupInfo.hStdOutput = raw(&output);
            start.StartupInfo.hStdError = raw(&error);
            start.lpAttributeList = attributes.as_ptr();
            let mut flags =
                EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT;
            if !io::IsTerminal::is_terminal(&io::stdout()) {
                flags |= CREATE_NO_WINDOW;
            }
            // SAFETY: NUL-terminated texts, a double NUL behind the environment, and attributes whose values live
            // through the call.
            let done = unsafe {
                CreateProcessW(
                    program.as_ptr(),
                    line.as_mut_ptr(),
                    null(),
                    null(),
                    1,
                    flags,
                    environment.as_ptr().cast(),
                    folder.as_ptr(),
                    (&raw const start).cast(),
                    &mut made,
                )
            };
            if done == 0 {
                return Err(os_failed("cannot start the program"));
            }
            Ok(Self {
                _desktop: desktop,
                process: own(made.hProcess, STAGE)?,
                thread: own(made.hThread, STAGE)?,
            })
        })
    }

    /// Whether the process is what was asked for: in this container and job, with the file capabilities alone.
    fn verify(
        &self,
        container: &Container,
        capabilities: &[Sid],
        job: &WindowsJobGuard,
    ) -> Result<(), SandboxError> {
        let mut token = null_mut();
        // SAFETY: a live process and an out pointer.
        if unsafe { OpenProcessToken(self.process.as_raw_handle(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(os_failed("cannot open the program's token"));
        }
        let token = own(token, STAGE)?;
        let mut in_job = 0;
        // SAFETY: live handles and an out pointer.
        let asked = unsafe { IsProcessInJob(self.process.as_raw_handle(), job.raw(), &mut in_job) };
        let named = token_information(&token, TokenAppContainerSid)?;
        let held = token_information(&token, TokenCapabilities)?;
        // SAFETY: Windows filled both buffers with these structures. The SIDs they point to lie in the buffers.
        let (same, only_files) = unsafe {
            let named = &*named.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>();
            let held = &*held.as_ptr().cast::<TOKEN_GROUPS>();
            let held = std::slice::from_raw_parts(held.Groups.as_ptr(), held.GroupCount as usize);
            let known = |sid: PSID| {
                capabilities
                    .iter()
                    .any(|file| EqualSid(file.as_ptr(), sid) != 0)
            };
            (
                !named.TokenAppContainer.is_null()
                    && EqualSid(named.TokenAppContainer, container.sid) != 0,
                held.iter().all(|group| known(group.Sid)),
            )
        };
        if asked != 0
            && in_job != 0
            && same
            && only_files
            && token_number(&token, TokenIsAppContainer)? != 0
        {
            return Ok(());
        }
        Err(failed(
            "the program did not get the container it was meant for",
        ))
    }

    fn resume_and_wait(self) -> Result<u32, SandboxError> {
        let mut code = 0;
        // SAFETY: live handles and an out pointer.
        unsafe {
            if ResumeThread(self.thread.as_raw_handle()) == u32::MAX {
                return Err(os_failed("cannot let the program run"));
            }
            if WaitForSingleObject(self.process.as_raw_handle(), INFINITE) != WAIT_OBJECT_0
                || GetExitCodeProcess(self.process.as_raw_handle(), &mut code) == 0
            {
                return Err(os_failed("cannot wait for the program"));
            }
        }
        Ok(code)
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        // SAFETY: a live handle. For a program that ended already this does nothing.
        unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
    }
}

/// The extra attributes of a process that is being created.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> Result<Self, SandboxError> {
        let mut size = 0;
        // SAFETY: asks for the size, then uses a buffer of that size.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size);
            let mut list = Self(vec![0; size.div_ceil(size_of::<usize>())]);
            if InitializeProcThreadAttributeList(list.as_ptr(), count, 0, &mut size) == 0 {
                std::mem::forget(list);
                return Err(os_failed("cannot describe the program"));
            }
            Ok(list)
        }
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    /// "value" has to live until the process is created.
    fn set(
        &mut self,
        name: usize,
        value: *const std::ffi::c_void,
        size: usize,
    ) -> Result<(), SandboxError> {
        // SAFETY: an initialized list. The caller keeps "value" alive.
        let done = unsafe {
            UpdateProcThreadAttribute(self.as_ptr(), 0, name, value, size, null_mut(), null())
        };
        if done == 0 {
            return Err(os_failed("cannot describe the program"));
        }
        Ok(())
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: initialized in "new" and deleted once.
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

/// Delete the containers of launchers that were ended before they could. Best effort.
fn sweep_left_containers() {
    let Some(folder) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(Path::new(&folder).join("Packages")) else {
        return;
    };
    for name in entries.flatten().map(|entry| entry.file_name()) {
        if launcher_of(&name).is_some_and(|pid| !is_running(pid)) {
            // SAFETY: a NUL-terminated name.
            unsafe { DeleteAppContainerProfile(wide(&name).as_ptr()) };
        }
    }
}

fn launcher_of(name: &OsStr) -> Option<u32> {
    let rest = name.to_str()?.strip_prefix(NAME_PREFIX)?;
    rest.split_once('.')?.0.parse().ok()
}

fn is_running(pid: u32) -> bool {
    /// ERROR_INVALID_PARAMETER: no process has the number.
    const NO_PROCESS: i32 = 87;
    // SAFETY: plain call. The handle is owned at once.
    let process = match own(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) }, STAGE) {
        Ok(process) => process,
        Err(SandboxError::Io { source, .. }) => return source.raw_os_error() != Some(NO_PROCESS),
        Err(_) => return true,
    };
    // SAFETY: a live handle.
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

#[cfg(test)]
#[path = "windows_launch_tests.rs"]
mod tests;
