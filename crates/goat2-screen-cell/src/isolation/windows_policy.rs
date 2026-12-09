// winnt.h JOB_OBJECT_LIMIT_* and JOB_OBJECT_UILIMIT_ALL.
pub const LIMIT_PROCESS_TIME: u32 = 0x0000_0002;
pub const LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
pub const LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
pub const LIMIT_DIE_ON_UNHANDLED_EXCEPTION: u32 = 0x0000_0400;
pub const LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
pub const LIMIT_SILENT_BREAKAWAY_OK: u32 = 0x0000_1000;
pub const LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
pub const UILIMIT_ALL: u32 = 0x0000_00FF;

/// Per-process memory ceiling, as the Linux address-space limit.
pub const MAX_PROCESS_MEMORY: usize = 512 * 1024 * 1024;
/// Cumulative user-mode CPU time for the child's lifetime, in 100 ns units (60 s).
pub const MAX_PROCESS_TIME_100NS: i64 = 60 * 10_000_000;

// PROCESS_MITIGATION_*_POLICY flag words (winnt.h).
pub const PROHIBIT_DYNAMIC_CODE: u32 = 1 << 0;
pub const DYNAMIC_CODE_ALLOW_THREAD_OPT_OUT: u32 = 1 << 1;
pub const DYNAMIC_CODE_ALLOW_REMOTE_DOWNGRADE: u32 = 1 << 2;
pub const RAISE_ON_INVALID_HANDLE: u32 = 1 << 0;
pub const HANDLE_EXCEPTIONS_PERMANENT: u32 = 1 << 1;
pub const DISABLE_EXTENSION_POINTS: u32 = 1 << 0;
pub const NO_CHILD_PROCESS_CREATION: u32 = 1 << 0;
pub const ALLOW_SECURE_PROCESS_CREATION: u32 = 1 << 2;

/// The limits read from JOBOBJECT_EXTENDED_LIMIT_INFORMATION.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JobLimits {
    pub limit_flags: u32,
    pub active_process_limit: u32,
    pub per_process_user_time_100ns: i64,
    pub process_memory_limit: usize,
}

impl JobLimits {
    /// The limits goat2-host-screen sets on the cell's job.
    #[cfg(test)]
    pub const fn required() -> Self {
        Self {
            limit_flags: LIMIT_ACTIVE_PROCESS
                | LIMIT_PROCESS_MEMORY
                | LIMIT_PROCESS_TIME
                | LIMIT_DIE_ON_UNHANDLED_EXCEPTION
                | LIMIT_KILL_ON_JOB_CLOSE,
            active_process_limit: 1,
            per_process_user_time_100ns: MAX_PROCESS_TIME_100NS,
            process_memory_limit: MAX_PROCESS_MEMORY,
        }
    }
}

/// Accepts the job when every required limit is set and at least as strict; refuses any
/// breakaway permission.
pub fn check_job_limits(limits: &JobLimits) -> Result<(), String> {
    let flags = limits.limit_flags;
    if flags & (LIMIT_BREAKAWAY_OK | LIMIT_SILENT_BREAKAWAY_OK) != 0 {
        return Err("job allows breakaway".into());
    }
    if flags & LIMIT_ACTIVE_PROCESS == 0 || limits.active_process_limit != 1 {
        return Err(format!(
            "active process limit must be 1, found {}",
            if flags & LIMIT_ACTIVE_PROCESS == 0 {
                "none".to_owned()
            } else {
                limits.active_process_limit.to_string()
            }
        ));
    }
    if flags & LIMIT_PROCESS_MEMORY == 0
        || limits.process_memory_limit == 0
        || limits.process_memory_limit > MAX_PROCESS_MEMORY
    {
        return Err(format!(
            "process memory limit must be at most {MAX_PROCESS_MEMORY} bytes"
        ));
    }
    if flags & LIMIT_PROCESS_TIME == 0
        || limits.per_process_user_time_100ns <= 0
        || limits.per_process_user_time_100ns > MAX_PROCESS_TIME_100NS
    {
        return Err("process CPU time limit must be at most 60 s".into());
    }
    if flags & LIMIT_DIE_ON_UNHANDLED_EXCEPTION == 0 {
        return Err("job must end the process on an unhandled exception".into());
    }
    // Without it, closing the last job handle would leave the process running unconfined.
    if flags & LIMIT_KILL_ON_JOB_CLOSE == 0 {
        return Err("job must kill the process when the job is closed".into());
    }
    Ok(())
}

/// Accepts the job's UI restrictions when all eight JOB_OBJECT_UILIMIT_* flags are set.
pub fn check_ui_limits(restrictions: u32) -> Result<(), String> {
    if restrictions & UILIMIT_ALL != UILIMIT_ALL {
        return Err(format!(
            "UI restrictions {restrictions:#x} lack {:#x}",
            UILIMIT_ALL & !restrictions
        ));
    }
    Ok(())
}

/// What to do about one mitigation policy that may still be turned on at runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MitigationStep {
    Active,
    Enable(u32),
}

/// ProhibitDynamicCode, with no per-thread opt-out or remote downgrade (QuickJS has no JIT).
pub fn dynamic_code_step(flags: u32) -> Result<MitigationStep, String> {
    if flags & (DYNAMIC_CODE_ALLOW_THREAD_OPT_OUT | DYNAMIC_CODE_ALLOW_REMOTE_DOWNGRADE) != 0 {
        return Err(format!("dynamic code policy {flags:#x} allows an opt-out"));
    }
    Ok(if flags & PROHIBIT_DYNAMIC_CODE != 0 {
        MitigationStep::Active
    } else {
        MitigationStep::Enable(PROHIBIT_DYNAMIC_CODE)
    })
}

/// Invalid handle use raises an exception, permanently.
pub fn strict_handle_step(flags: u32) -> MitigationStep {
    let want = RAISE_ON_INVALID_HANDLE | HANDLE_EXCEPTIONS_PERMANENT;
    if flags & want == want {
        MitigationStep::Active
    } else {
        MitigationStep::Enable(want)
    }
}

/// Legacy extension points (AppInit DLLs, Winsock layered providers) stay disabled.
pub fn extension_point_step(flags: u32) -> MitigationStep {
    if flags & DISABLE_EXTENSION_POINTS != 0 {
        MitigationStep::Active
    } else {
        MitigationStep::Enable(DISABLE_EXTENSION_POINTS)
    }
}

/// The child-process policy is set at process creation (SetProcessMitigationPolicy does not
/// document it), so the child only verifies it.
pub fn check_child_process(flags: u32) -> Result<(), String> {
    if flags & NO_CHILD_PROCESS_CREATION == 0 {
        return Err("child process creation is not restricted".into());
    }
    if flags & ALLOW_SECURE_PROCESS_CREATION != 0 {
        return Err("child process policy allows secure processes".into());
    }
    Ok(())
}

/// Variable names in a GetEnvironmentStringsW block (NAME=value entries, each NUL-terminated,
/// the block ending with an empty entry). A name may start with '=' (the per-drive working
/// directories, "=C:=C:\\..."), so the separator is the first '=' after the first unit.
pub fn env_block_names(block: &[u16]) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    let mut pos = 0;
    loop {
        match block.get(pos) {
            None => return Err("environment block is not terminated".into()),
            Some(0) => return Ok(names),
            Some(_) => {}
        }
        let Some(len) = block[pos..].iter().position(|&unit| unit == 0) else {
            return Err("environment block is not terminated".into());
        };
        let entry = &block[pos..pos + len];
        pos += len + 1;
        let end = entry
            .iter()
            .skip(1)
            .position(|&unit| unit == u16::from(b'='))
            .map_or(entry.len(), |pos| pos + 1);
        names.push(
            String::from_utf16(&entry[..end])
                .map_err(|_| "environment variable name is not valid UTF-16".to_owned())?,
        );
    }
}
