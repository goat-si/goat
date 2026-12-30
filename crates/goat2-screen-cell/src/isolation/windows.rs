use super::windows_policy::{self as policy, JobLimits, MitigationStep};
use std::{ffi::c_void, io, mem::size_of, ptr};

type Handle = *mut c_void;
type Bool = i32;

const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_IS_APP_CONTAINER: i32 = 29;
const TOKEN_CAPABILITIES: i32 = 30;

// PROCESS_MITIGATION_POLICY.
const PROCESS_DYNAMIC_CODE_POLICY: i32 = 2;
const PROCESS_STRICT_HANDLE_CHECK_POLICY: i32 = 3;
const PROCESS_EXTENSION_POINT_DISABLE_POLICY: i32 = 6;
const PROCESS_SIGNATURE_POLICY: i32 = 8;
const PROCESS_IMAGE_LOAD_POLICY: i32 = 10;
const PROCESS_CHILD_PROCESS_POLICY: i32 = 13;

const PREFER_SYSTEM32_IMAGES: u32 = 1 << 2;
const MICROSOFT_SIGNED_ONLY: u32 = 1 << 0;

// JOBOBJECTINFOCLASS.
const JOB_OBJECT_BASIC_UI_RESTRICTIONS: i32 = 4;
const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;

// PROCESSINFOCLASS ProcessBasicInformation, and ProcessHandleInformation (Windows 8 and later).
const PROCESS_BASIC_INFORMATION: u32 = 0;
const PROCESS_HANDLE_INFORMATION: u32 = 51;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;
const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023_u32 as i32;
const OBJ_INHERIT: u32 = 0x0000_0002;
const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;
const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;

#[repr(C)]
struct JobBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[repr(C)]
struct JobExtendedLimitInformation {
    basic: JobBasicLimitInformation,
    io_counters: [u64; 6],
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<JobExtendedLimitInformation>() == 144);

#[repr(C)]
#[derive(Clone, Copy)]
struct HandleTableEntry {
    handle_value: Handle,
    handle_count: usize,
    pointer_count: usize,
    granted_access: u32,
    object_type_index: u32,
    handle_attributes: u32,
    reserved: u32,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<HandleTableEntry>() == 40);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> Handle;
    fn CloseHandle(h_object: Handle) -> Bool;
    fn IsProcessInJob(process_handle: Handle, job_handle: Handle, result: *mut Bool) -> Bool;
    fn QueryInformationJobObject(
        h_job: Handle,
        info_class: i32,
        info: *mut c_void,
        info_length: u32,
        return_length: *mut u32,
    ) -> Bool;
    fn GetProcessMitigationPolicy(
        h_process: Handle,
        mitigation_policy: i32,
        lp_buffer: *mut c_void,
        dw_length: usize,
    ) -> Bool;
    fn SetProcessMitigationPolicy(
        mitigation_policy: i32,
        lp_buffer: *const c_void,
        dw_length: usize,
    ) -> Bool;
    fn GetEnvironmentStringsW() -> *mut u16;
    fn FreeEnvironmentStringsW(block: *mut u16) -> Bool;
    fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> Bool;
    fn GetStdHandle(std_handle: u32) -> Handle;
    fn SetHandleInformation(h_object: Handle, mask: u32, flags: u32) -> Bool;
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process_handle: Handle,
        info_class: u32,
        info: *mut c_void,
        info_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(
        process_handle: Handle,
        desired_access: u32,
        token_handle: *mut Handle,
    ) -> Bool;
    fn GetTokenInformation(
        token_handle: Handle,
        token_information_class: i32,
        token_information: *mut c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> Bool;
}

struct OwnedHandle(Handle);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

fn os_error(call: &str) -> io::Error {
    io::Error::other(format!("{call}: {}", io::Error::last_os_error()))
}

/// The names in this process's environment block.
fn environment_names() -> io::Result<Vec<String>> {
    let block = unsafe { GetEnvironmentStringsW() };
    if block.is_null() {
        return Err(os_error("GetEnvironmentStringsW"));
    }
    // SAFETY: the block is a sequence of NUL-terminated entries ending with an empty one;
    // the scan stops at that empty entry, and the slice covers it.
    let len = unsafe {
        let mut pos = 0usize;
        while *block.add(pos) != 0 {
            while *block.add(pos) != 0 {
                pos += 1;
            }
            pos += 1;
        }
        pos + 1
    };
    let names = policy::env_block_names(unsafe { std::slice::from_raw_parts(block, len) });
    unsafe { FreeEnvironmentStringsW(block) };
    names.map_err(io::Error::other)
}

/// Checks the environment against the allowlist (nothing else may have reached the child),
/// then deletes every variable and fails unless the block is empty afterwards.
pub(super) fn clear_environment() -> io::Result<()> {
    let names = environment_names()?;
    super::validate_windows_env_keys(names.iter().map(String::as_str)).map_err(io::Error::other)?;
    #[cfg(target_arch = "aarch64")]
    if std::env::var_os("PROCESSOR_ARCHITECTURE").is_some_and(|value| value != "ARM64") {
        return Err(io::Error::other("PROCESSOR_ARCHITECTURE is not ARM64"));
    }
    for name in &names {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        if unsafe { SetEnvironmentVariableW(wide.as_ptr(), ptr::null()) } == 0 {
            return Err(os_error("SetEnvironmentVariableW"));
        }
    }
    let left = environment_names()?;
    if !left.is_empty() {
        return Err(io::Error::other(format!(
            "{} variables remain after clearing",
            left.len()
        )));
    }
    Ok(())
}

fn verify_token(process: Handle) -> io::Result<()> {
    let mut raw_token: Handle = ptr::null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw_token) } == 0 || raw_token.is_null()
    {
        return Err(os_error("OpenProcessToken"));
    }
    let token = OwnedHandle(raw_token);

    let mut is_app_container: u32 = 0;
    let mut returned: u32 = 0;
    if unsafe {
        GetTokenInformation(
            token.0,
            TOKEN_IS_APP_CONTAINER,
            (&mut is_app_container as *mut u32).cast(),
            size_of::<u32>() as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(os_error("TokenIsAppContainer"));
    }
    if is_app_container != 1 {
        return Err(io::Error::other(
            "TokenIsAppContainer: child process is not running inside an AppContainer",
        ));
    }

    let mut needed: u32 = 0;
    unsafe {
        GetTokenInformation(token.0, TOKEN_CAPABILITIES, ptr::null_mut(), 0, &mut needed);
    }
    if needed < size_of::<u32>() as u32 {
        return Err(os_error("TokenCapabilities"));
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    let mut actual: u32 = 0;
    if unsafe {
        GetTokenInformation(
            token.0,
            TOKEN_CAPABILITIES,
            buf.as_mut_ptr().cast(),
            (buf.len() * size_of::<u64>()) as u32,
            &mut actual,
        )
    } == 0
    {
        return Err(os_error("TokenCapabilities"));
    }
    let group_count = u32::from_ne_bytes(
        buf[0].to_ne_bytes()[..size_of::<u32>()]
            .try_into()
            .expect("u32 slice"),
    );
    if group_count != 0 {
        return Err(io::Error::other(format!(
            "TokenCapabilities: expected 0 capabilities, found {group_count}"
        )));
    }
    Ok(())
}

/// The limits of the job this process runs in (the innermost one when nested).
fn job_limits() -> io::Result<JobLimits> {
    // SAFETY: plain-data struct; a null job handle queries the calling process's job.
    let mut info: JobExtendedLimitInformation = unsafe { std::mem::zeroed() };
    if unsafe {
        QueryInformationJobObject(
            ptr::null_mut(),
            JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
            (&mut info as *mut JobExtendedLimitInformation).cast(),
            size_of::<JobExtendedLimitInformation>() as u32,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(os_error("QueryInformationJobObject(ExtendedLimit)"));
    }
    Ok(JobLimits {
        limit_flags: info.basic.limit_flags,
        active_process_limit: info.basic.active_process_limit,
        per_process_user_time_100ns: info.basic.per_process_user_time_limit,
        process_memory_limit: info.process_memory_limit,
    })
}

fn verify_job(process: Handle) -> io::Result<()> {
    let mut in_job: Bool = 0;
    if unsafe { IsProcessInJob(process, ptr::null_mut(), &mut in_job) } == 0 {
        return Err(os_error("IsProcessInJob"));
    }
    if in_job == 0 {
        return Err(io::Error::other(
            "child process is not assigned to a Job object",
        ));
    }
    policy::check_job_limits(&job_limits()?).map_err(io::Error::other)?;
    let mut ui: u32 = 0;
    if unsafe {
        QueryInformationJobObject(
            ptr::null_mut(),
            JOB_OBJECT_BASIC_UI_RESTRICTIONS,
            (&mut ui as *mut u32).cast(),
            size_of::<u32>() as u32,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(os_error("QueryInformationJobObject(UIRestrictions)"));
    }
    policy::check_ui_limits(ui).map_err(io::Error::other)
}

fn mitigation(process: Handle, kind: i32, name: &str) -> io::Result<u32> {
    let mut flags: u32 = 0;
    if unsafe {
        GetProcessMitigationPolicy(
            process,
            kind,
            (&mut flags as *mut u32).cast(),
            size_of::<u32>(),
        )
    } == 0
    {
        return Err(os_error(name));
    }
    Ok(flags)
}

/// Reads a policy, turns it on when the step says so, and reads it back.
fn enforce_mitigation(
    process: Handle,
    kind: i32,
    name: &str,
    step: impl Fn(u32) -> Result<MitigationStep, String>,
) -> io::Result<()> {
    let flags = mitigation(process, kind, name)?;
    let MitigationStep::Enable(bits) =
        step(flags).map_err(|e| io::Error::other(format!("{name}: {e}")))?
    else {
        return Ok(());
    };
    let wanted = flags | bits;
    if unsafe { SetProcessMitigationPolicy(kind, (&wanted as *const u32).cast(), size_of::<u32>()) }
        == 0
    {
        return Err(os_error(name));
    }
    match step(mitigation(process, kind, name)?) {
        Ok(MitigationStep::Active) => Ok(()),
        Ok(MitigationStep::Enable(_)) => Err(io::Error::other(format!(
            "{name}: still inactive after enabling it"
        ))),
        Err(e) => Err(io::Error::other(format!("{name}: {e}"))),
    }
}

/// The mitigations the child may turn on itself; the parent sets them at creation already.
/// Win32k system call disabling stays with the parent, which has an opt-out for security
/// products that inject win32k-calling DLLs.
pub(super) fn enforce_runtime_mitigations(process: Handle) -> io::Result<()> {
    enforce_mitigation(
        process,
        PROCESS_DYNAMIC_CODE_POLICY,
        "ProcessDynamicCodePolicy",
        policy::dynamic_code_step,
    )?;
    enforce_mitigation(
        process,
        PROCESS_STRICT_HANDLE_CHECK_POLICY,
        "ProcessStrictHandleCheckPolicy",
        |flags| Ok(policy::strict_handle_step(flags)),
    )?;
    enforce_mitigation(
        process,
        PROCESS_EXTENSION_POINT_DISABLE_POLICY,
        "ProcessExtensionPointDisablePolicy",
        |flags| Ok(policy::extension_point_step(flags)),
    )
}

fn verify_child_process_policy(process: Handle) -> io::Result<()> {
    let flags = mitigation(
        process,
        PROCESS_CHILD_PROCESS_POLICY,
        "ProcessChildProcessPolicy",
    )?;
    policy::check_child_process(flags)
        .map_err(|e| io::Error::other(format!("ProcessChildProcessPolicy: {e}")))
}

/// Every handle this process holds, with its attributes.
fn handle_table(process: Handle) -> io::Result<Vec<HandleTableEntry>> {
    const HEADER: usize = 2 * size_of::<usize>();
    let mut bytes: usize = 64 * 1024;
    for _ in 0..8 {
        let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let len = buf.len() * size_of::<usize>();
        let mut needed: u32 = 0;
        let status = unsafe {
            NtQueryInformationProcess(
                process,
                PROCESS_HANDLE_INFORMATION,
                buf.as_mut_ptr().cast(),
                u32::try_from(len).map_err(|_| io::Error::other("handle table too large"))?,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH || status == STATUS_BUFFER_TOO_SMALL {
            bytes = (needed as usize).max(len * 2);
            continue;
        }
        if status < 0 {
            return Err(io::Error::other(format!(
                "NtQueryInformationProcess(ProcessHandleInformation): NTSTATUS {status:#010x}"
            )));
        }
        let count = buf[0];
        let fits = count
            .checked_mul(size_of::<HandleTableEntry>())
            .and_then(|n| n.checked_add(HEADER))
            .is_some_and(|n| n <= len);
        if !fits {
            return Err(io::Error::other("handle table larger than its buffer"));
        }
        // SAFETY: the entries follow the two-word header and fit the buffer (checked);
        // the buffer is pointer-aligned.
        let entries = unsafe {
            std::slice::from_raw_parts(buf.as_ptr().add(2).cast::<HandleTableEntry>(), count)
        };
        return Ok(entries.to_vec());
    }
    Err(io::Error::other("handle table kept growing"))
}

/// The console connection and current directory handles in this process's parameters. The
/// loader opens the current directory handle itself, and it may be inheritable; closing it
/// would break relative paths, so it is kept (and made non-inheritable).
///
/// PEB.ProcessParameters is at 4 pointers (winternl.h); in RTL_USER_PROCESS_PARAMETERS the
/// ConsoleHandle follows four ULONGs (offset 16) and CurrentDirectory.Handle follows the
/// console handle and flags, the three standard handles and CurrentDirectory.DosPath
/// (offset 16 + 7 pointers: 0x48 on 64-bit, 0x2C on 32-bit Windows).
fn parameter_handles(process: Handle) -> io::Result<[Handle; 2]> {
    const PTR: usize = size_of::<usize>();
    let mut basic = [0usize; 6];
    let status = unsafe {
        NtQueryInformationProcess(
            process,
            PROCESS_BASIC_INFORMATION,
            basic.as_mut_ptr().cast(),
            size_of::<[usize; 6]>() as u32,
            ptr::null_mut(),
        )
    };
    if status < 0 {
        return Err(io::Error::other(format!(
            "NtQueryInformationProcess(ProcessBasicInformation): NTSTATUS {status:#010x}"
        )));
    }
    let peb = basic[1] as *const u8;
    if peb.is_null() {
        return Err(io::Error::other("process environment block not found"));
    }
    // SAFETY: the PEB and its process parameters live for the whole process.
    let params = unsafe { peb.add(4 * PTR).cast::<*const u8>().read_unaligned() };
    if params.is_null() {
        return Err(io::Error::other("process parameters not found"));
    }
    Ok(unsafe {
        [
            params.add(16).cast::<Handle>().read_unaligned(),
            params.add(16 + 7 * PTR).cast::<Handle>().read_unaligned(),
        ]
    })
}

/// Closes every inheritable handle except stdin, stdout, stderr and the parameter handles
/// above, makes those non-inheritable, and fails unless no inheritable handle is left. The
/// parent passes only the three stdio handles (PROC_THREAD_ATTRIBUTE_HANDLE_LIST); this is
/// the child's own check, the Windows counterpart of close_range on Linux.
pub(super) fn close_inherited_handles(process: Handle) -> io::Result<()> {
    let mut keep: Vec<Handle> = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
        .into_iter()
        .map(|which| unsafe { GetStdHandle(which) })
        .collect();
    keep.extend(parameter_handles(process)?);
    keep.retain(|&h| !h.is_null() && h != INVALID_HANDLE_VALUE);
    for entry in handle_table(process)? {
        if entry.handle_attributes & OBJ_INHERIT != 0
            && !keep.contains(&entry.handle_value)
            && unsafe { CloseHandle(entry.handle_value) } == 0
        {
            return Err(os_error("CloseHandle"));
        }
    }
    for entry in handle_table(process)? {
        if entry.handle_attributes & OBJ_INHERIT != 0
            && unsafe { SetHandleInformation(entry.handle_value, HANDLE_FLAG_INHERIT, 0) } == 0
        {
            return Err(os_error("SetHandleInformation"));
        }
    }
    no_inheritable_handles(process)
}

fn no_inheritable_handles(process: Handle) -> io::Result<()> {
    let left = handle_table(process)?
        .iter()
        .filter(|entry| entry.handle_attributes & OBJ_INHERIT != 0)
        .count();
    if left != 0 {
        return Err(io::Error::other(format!(
            "{left} inheritable handles remain"
        )));
    }
    Ok(())
}

/// Read everything back once all steps are done. An AppContainer without capabilities has no network and its own
/// names for shared memory, so the token is what proves both.
fn verify(process: Handle) -> io::Result<()> {
    verify_token(process)?;
    verify_job(process)?;
    verify_child_process_policy(process)?;
    let active = |kind, name: &str, step: fn(u32) -> Result<MitigationStep, String>| match step(
        mitigation(process, kind, name)?,
    ) {
        Ok(MitigationStep::Active) => Ok(()),
        _ => Err(io::Error::other(format!("{name}: not active"))),
    };
    active(
        PROCESS_DYNAMIC_CODE_POLICY,
        "ProcessDynamicCodePolicy",
        policy::dynamic_code_step,
    )?;
    active(
        PROCESS_STRICT_HANDLE_CHECK_POLICY,
        "ProcessStrictHandleCheckPolicy",
        |flags| Ok(policy::strict_handle_step(flags)),
    )?;
    active(
        PROCESS_EXTENSION_POINT_DISABLE_POLICY,
        "ProcessExtensionPointDisablePolicy",
        |flags| Ok(policy::extension_point_step(flags)),
    )?;
    if !environment_names()?.is_empty() {
        return Err(io::Error::other("the environment is not empty"));
    }
    no_inheritable_handles(process)
}

fn harden_delayed_mitigations(process: Handle) {
    // Best-effort delayed mitigations; preserve any flags already set at process creation.
    let mut image_load: u32 = 0;
    let _ = unsafe {
        GetProcessMitigationPolicy(
            process,
            PROCESS_IMAGE_LOAD_POLICY,
            (&mut image_load as *mut u32).cast(),
            size_of::<u32>(),
        )
    };
    image_load |= PREFER_SYSTEM32_IMAGES;
    let _ = unsafe {
        SetProcessMitigationPolicy(
            PROCESS_IMAGE_LOAD_POLICY,
            (&image_load as *const u32).cast(),
            size_of::<u32>(),
        )
    };

    let mut signature: u32 = 0;
    let _ = unsafe {
        GetProcessMitigationPolicy(
            process,
            PROCESS_SIGNATURE_POLICY,
            (&mut signature as *mut u32).cast(),
            size_of::<u32>(),
        )
    };
    signature |= MICROSOFT_SIGNED_ONLY;
    let _ = unsafe {
        SetProcessMitigationPolicy(
            PROCESS_SIGNATURE_POLICY,
            (&signature as *const u32).cast(),
            size_of::<u32>(),
        )
    };
}

pub(super) fn apply() -> io::Result<()> {
    // Each error names its step first: the protocol's fatal frame keeps the text before ':'.
    let step = |name, error| io::Error::other(format!("{name}: {error}"));
    let process = unsafe { GetCurrentProcess() };
    verify_token(process)?;
    clear_environment().map_err(|e| step("clear environment", e))?;
    verify_job(process).map_err(|e| step("job", e))?;
    verify_child_process_policy(process)?;
    enforce_runtime_mitigations(process)?;
    close_inherited_handles(process).map_err(|e| step("close handles", e))?;
    harden_delayed_mitigations(process);
    verify(process).map_err(|e| step("self-check", e))
}

/// The steps that do not need the host's AppContainer, for this crate's Windows tests.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) mod testing {
    use super::*;

    pub fn clear_environment() -> io::Result<()> {
        super::clear_environment()
    }

    pub fn close_inherited_handles() -> io::Result<()> {
        super::close_inherited_handles(unsafe { GetCurrentProcess() })
    }

    pub fn enforce_runtime_mitigations() -> io::Result<()> {
        super::enforce_runtime_mitigations(unsafe { GetCurrentProcess() })
    }

    pub fn verify_job() -> io::Result<()> {
        super::verify_job(unsafe { GetCurrentProcess() })
    }

    pub fn job_limits() -> io::Result<JobLimits> {
        super::job_limits()
    }

    pub fn mitigation_flags(kind: i32) -> io::Result<u32> {
        super::mitigation(unsafe { GetCurrentProcess() }, kind, "mitigation")
    }

    pub const DYNAMIC_CODE_POLICY: i32 = PROCESS_DYNAMIC_CODE_POLICY;
    pub const STRICT_HANDLE_CHECK_POLICY: i32 = PROCESS_STRICT_HANDLE_CHECK_POLICY;

    /// True while the handle value names an open handle.
    pub fn handle_is_open(handle: usize) -> bool {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetHandleInformation(h_object: Handle, flags: *mut u32) -> Bool;
        }
        let mut flags = 0u32;
        unsafe { GetHandleInformation(handle as Handle, &mut flags) != 0 }
    }

    /// Marks a handle inheritable, so a child started next receives it.
    pub fn make_inheritable(handle: usize) -> io::Result<()> {
        if unsafe {
            SetHandleInformation(handle as Handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
        } == 0
        {
            return Err(os_error("SetHandleInformation"));
        }
        Ok(())
    }

    /// Puts this process in a new job carrying the host's extended limits (no UI limits: a
    /// nested job may not have them). The job handle is leaked on purpose: the job must
    /// outlive the test.
    pub fn confine_to_new_job() -> io::Result<()> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
            fn SetInformationJobObject(
                job: Handle,
                info_class: i32,
                info: *const c_void,
                info_length: u32,
            ) -> Bool;
            fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
        }
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(os_error("CreateJobObjectW"));
        }
        let required = JobLimits::required();
        // SAFETY: plain-data struct.
        let mut info: JobExtendedLimitInformation = unsafe { std::mem::zeroed() };
        info.basic.limit_flags = required.limit_flags;
        info.basic.active_process_limit = required.active_process_limit;
        info.basic.per_process_user_time_limit = required.per_process_user_time_100ns;
        info.process_memory_limit = required.process_memory_limit;
        if unsafe {
            SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                (&info as *const JobExtendedLimitInformation).cast(),
                size_of::<JobExtendedLimitInformation>() as u32,
            )
        } == 0
        {
            return Err(os_error("SetInformationJobObject"));
        }
        if unsafe { AssignProcessToJobObject(job, GetCurrentProcess()) } == 0 {
            return Err(os_error("AssignProcessToJobObject"));
        }
        Ok(())
    }
}
