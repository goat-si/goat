//! File permissions for the container of a Windows launch.
//!
//! An AppContainer reaches a file only when the file's ACL names the container, one of its capabilities or all
//! containers. Every pair of path and access has a capability of its own, with a name made from the path and the
//! file's identity. It is granted once and stays there. Only a launch whose policy names the path carries the
//! capability, so the entry opens nothing for anybody else.
//!
//! Windows ignores deny entries for containers and capabilities. What must stay as it is therefore gets a
//! protected ACL in which no container may write. The entries of the user are kept as they are.

use std::collections::BTreeSet;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::rc::Rc;

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GetNamedSecurityInfoW, SE_FILE_OBJECT, SET_ACCESS, SetEntriesInAclW,
    SetNamedSecurityInfoW, TRUSTEE_IS_SID,
};
use windows_sys::Win32::Security::{
    ACE_HEADER, ACL, ACL_REVISION, AddAccessAllowedAceEx, AddAce, CONTAINER_INHERIT_ACE,
    DACL_SECURITY_INFORMATION, DeriveCapabilitySidsFromName, EqualSid, GetAce,
    GetSecurityDescriptorControl, GetSidIdentifierAuthority, GetSidSubAuthority,
    GetSidSubAuthorityCount, INHERIT_ONLY_ACE, INHERITED_ACE, InitializeAcl,
    InitializeSecurityDescriptor, OBJECT_INHERIT_ACE, PROTECTED_DACL_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED,
    SE_DACL_PROTECTED, SECURITY_DESCRIPTOR, SetFileSecurityW, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

use crate::error::SandboxError;
use crate::policy::SandboxPolicy;
use crate::windows_runtime::own;
use crate::workspace_protect::{
    Placeholder, ProtectedState, WorkspaceProtection, contains, real_root,
    resolve_container_protection,
};

/// Read, list and run.
const READ: u32 = 0x0012_00A9;
/// Everything but changing permissions and removing what is in a folder without a right on it.
const WRITE: u32 = 0x0013_01BF;
const DELETE: u32 = 0x0001_0000;
const READ_CONTROL: u32 = 0x0002_0000;
const INHERIT: u32 = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
/// The types of entries that are understood here: allow and deny, and the same two with a condition. All have a mask
/// and a SID behind their header. No other type is usual on files.
const ALLOW: u8 = 0;
const DENY: u8 = 1;
const ALLOW_IF: u8 = 9;
const DENY_IF: u8 = 10;
/// Folders that a launch with a writable workspace protects.
const PROTECTED_NAMES: [&str; 4] = [".git", ".goat2", ".claude", ".cursor"];
/// How long a launch waits for another one that changes permissions.
const LOCK_WAIT_MS: u32 = 120_000;

fn failed(detail: String) -> SandboxError {
    SandboxError::EnforcementFailed {
        stage: "windows_files",
        detail,
    }
}

fn os_failed(what: &str, path: &Path, code: u32) -> SandboxError {
    let error = io::Error::from_raw_os_error(code.cast_signed());
    failed(format!("{what} {path:?}: {error}"))
}

pub(crate) fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// A SID that Windows allocated.
#[derive(Debug)]
pub(crate) struct Sid(PSID);

impl Sid {
    pub(crate) fn as_ptr(&self) -> PSID {
        self.0
    }

    /// The SID of a capability with a name of our own. No Windows component knows it.
    fn capability(name: &str) -> Result<Self, SandboxError> {
        let name = wide(name.as_ref());
        let (mut groups, mut group_count) = (null_mut(), 0);
        let (mut sids, mut count) = (null_mut(), 0);
        // SAFETY: a NUL-terminated name and four out pointers. The arrays and their SIDs belong to us.
        unsafe {
            if DeriveCapabilitySidsFromName(
                name.as_ptr(),
                &mut groups,
                &mut group_count,
                &mut sids,
                &mut count,
            ) == 0
            {
                let error = io::Error::last_os_error();
                return Err(failed(format!("cannot name a capability: {error}")));
            }
            for i in 0..group_count as usize {
                LocalFree((*groups.add(i)).cast());
            }
            LocalFree(groups.cast());
            let first = if count == 0 { null_mut() } else { *sids };
            for i in 1..count as usize {
                LocalFree((*sids.add(i)).cast());
            }
            LocalFree(sids.cast());
            if first.is_null() {
                return Err(failed("Windows made no capability".to_owned()));
            }
            Ok(Self(first))
        }
    }

    /// The capability for one use of one folder or file. A renamed folder keeps its identity and gets another
    /// path, and a new one in its place gets another identity, so neither answers to the old name.
    fn for_path(usage: &str, path: &Path) -> Result<Self, SandboxError> {
        use std::fmt::Write as _;
        let mut hash = Sha256::new();
        hash.update(identity(path)?);
        // Windows compares names without letter case.
        hash.update(path.to_string_lossy().to_lowercase().as_bytes());
        let mut name = format!("goat2.sandbox.{usage}.");
        for byte in hash.finalize() {
            let _ = write!(name, "{byte:02x}");
        }
        Self::capability(&name)
    }
}

/// The volume and the number of a file on it.
fn identity(path: &Path) -> Result<[u8; 24], SandboxError> {
    let look = |error: io::Error| failed(format!("cannot look at {path:?}: {error}"));
    let file = std::fs::File::options()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(look)?;
    // SAFETY: a live handle and a structure of the size that is given.
    let info = unsafe {
        let mut info: FILE_ID_INFO = std::mem::zeroed();
        let size = size_of::<FILE_ID_INFO>() as u32;
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size,
        ) == 0
        {
            return Err(look(io::Error::last_os_error()));
        }
        info
    };
    let mut out = [0; 24];
    out[..8].copy_from_slice(&info.VolumeSerialNumber.to_le_bytes());
    out[8..].copy_from_slice(&info.FileId.Identifier);
    Ok(out)
}

/// Whether "sid" stands for a container, for all of them or for a capability, whoever made it.
fn is_of_containers(sid: PSID) -> bool {
    // SAFETY: "sid" comes from a valid list. The first part is read only when it exists.
    unsafe {
        (*GetSidIdentifierAuthority(sid)).Value == [0, 0, 0, 0, 0, 15]
            && *GetSidSubAuthorityCount(sid) >= 1
            && matches!(*GetSidSubAuthority(sid, 0), 2 | 3)
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: allocated by Windows with LocalAlloc and freed once.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// The access list of a file as it is now.
struct FileAcl {
    descriptor: PSECURITY_DESCRIPTOR,
    acl: *mut ACL,
}

impl Drop for FileAcl {
    fn drop(&mut self) {
        // SAFETY: allocated by GetNamedSecurityInfoW and freed once.
        unsafe { LocalFree(self.descriptor) };
    }
}

/// One entry that allows something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Allowed {
    mask: u32,
    /// Without the mark that it was inherited.
    flags: u32,
    /// Whether it holds only under a condition. What that says is not looked at.
    condition: bool,
}

impl Allowed {
    fn always(mask: u32, flags: u32) -> Self {
        Self {
            mask,
            flags,
            condition: false,
        }
    }
}

impl FileAcl {
    fn read(path: &Path) -> Result<Self, SandboxError> {
        let name = wide(path.as_os_str());
        let (mut acl, mut descriptor) = (null_mut(), null_mut());
        // SAFETY: a NUL-terminated name and two out pointers. "acl" points into "descriptor".
        let code = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut acl,
                null_mut(),
                &mut descriptor,
            )
        };
        if code != ERROR_SUCCESS {
            return Err(os_failed("cannot read the permissions of", path, code));
        }
        let read = Self { descriptor, acl };
        if read.acl.is_null() {
            // No list at all means that everybody may do everything, containers too.
            return Err(failed(format!(
                "{path:?} is on a drive or has a state without permissions"
            )));
        }
        Ok(read)
    }

    fn control(&self) -> u16 {
        let (mut control, mut revision) = (0, 0);
        // SAFETY: a live descriptor and two out pointers.
        unsafe { GetSecurityDescriptorControl(self.descriptor, &mut control, &mut revision) };
        control
    }

    fn is_protected(&self) -> bool {
        self.control() & SE_DACL_PROTECTED != 0
    }

    fn entries(&self) -> impl Iterator<Item = *mut ACE_HEADER> + '_ {
        // SAFETY: "acl" is a valid list for as long as "self" lives.
        let count = unsafe { (*self.acl).AceCount };
        (0..u32::from(count)).filter_map(|index| {
            let mut entry = null_mut();
            // SAFETY: as above, with an index inside the list.
            (unsafe { GetAce(self.acl, index, &mut entry) } != 0).then_some(entry.cast())
        })
    }

    /// What the list allows "sid".
    fn allowed(&self, sid: &Sid) -> Vec<Allowed> {
        // SAFETY: both are valid.
        self.allowed_where(|other| unsafe { EqualSid(other, sid.as_ptr()) != 0 })
    }

    /// Whether a container may do more than read, whichever launch it belongs to.
    fn lets_containers_write(&self) -> bool {
        self.allows_beyond(READ, is_of_containers)
    }

    /// Whether "wanted" may do more than "limit". An entry that is not understood may allow anything.
    fn allows_beyond(&self, limit: u32, wanted: impl Fn(PSID) -> bool) -> bool {
        let entries = self.allowed_where(wanted);
        self.has_unknown() || entries.iter().any(|entry| entry.mask & !limit != 0)
    }

    fn has_unknown(&self) -> bool {
        // SAFETY: entries come from a valid list.
        let mut kinds = self.entries().map(|entry| unsafe { (*entry).AceType });
        kinds.any(|kind| !matches!(kind, ALLOW | DENY | ALLOW_IF | DENY_IF))
    }

    fn allowed_where(&self, wanted: impl Fn(PSID) -> bool) -> Vec<Allowed> {
        self.entries()
            .filter_map(|entry| {
                // SAFETY: entries come from a valid list, and these types have a mask and a SID behind their header.
                unsafe {
                    let kind = (*entry).AceType;
                    (matches!(kind, ALLOW | ALLOW_IF) && wanted(entry_sid(entry))).then(|| {
                        Allowed {
                            mask: entry_mask(entry).read(),
                            flags: u32::from((*entry).AceFlags) & !INHERITED_ACE,
                            condition: kind == ALLOW_IF,
                        }
                    })
                }
            })
            .collect()
    }

    /// The list with this entry for "sid" in place of its other plain ones, in the order Windows wants. Inherited
    /// ones and those with a condition stay, so whoever needs exactly this one has to look again.
    fn with_entry(
        &self,
        path: &Path,
        sid: &Sid,
        mask: u32,
        flags: u32,
    ) -> Result<LocalAcl, SandboxError> {
        // SAFETY: all zeroes is a valid value of this plain struct.
        let mut entry: EXPLICIT_ACCESS_W = unsafe { std::mem::zeroed() };
        entry.grfAccessPermissions = mask;
        entry.grfAccessMode = SET_ACCESS;
        entry.grfInheritance = flags;
        entry.Trustee.TrusteeForm = TRUSTEE_IS_SID;
        entry.Trustee.ptstrName = sid.as_ptr().cast();
        let mut list = null_mut();
        // SAFETY: one entry with a live SID, a live list and an out pointer.
        let code = unsafe { SetEntriesInAclW(1, &entry, self.acl, &mut list) };
        if code != ERROR_SUCCESS {
            return Err(os_failed("cannot extend the permissions of", path, code));
        }
        Ok(LocalAcl(list))
    }

    /// The list as "keep" leaves it, and "added" behind it. "keep" sees every entry that allows containers
    /// something and answers what it may go on to do. Every entry becomes the file's own, because the list no
    /// longer follows the folder above.
    fn rebuilt(
        &self,
        path: &Path,
        keep: impl Fn(PSID, u32) -> u32,
        added: &[(&Sid, Allowed)],
    ) -> Result<Vec<u64>, SandboxError> {
        if self.has_unknown() {
            return Err(failed(format!(
                "{path:?} has a permission of an unusual type, which cannot be judged"
            )));
        }
        // A SID has at most 68 bytes, an entry 8 more.
        // SAFETY: "acl" is valid.
        let bytes = usize::from(unsafe { (*self.acl).AclSize }) + 80 * added.len() + 8;
        let mut buffer = vec![0u64; bytes.div_ceil(8)];
        let list: *mut ACL = buffer.as_mut_ptr().cast();
        let bad = || failed("cannot build a list of permissions".to_owned());
        let size = u32::try_from(buffer.len() * 8).map_err(|_| bad())?;
        // SAFETY: the buffer is aligned, of "size" bytes and large enough for everything added below.
        unsafe {
            if InitializeAcl(list, size, ACL_REVISION) == 0 {
                return Err(bad());
            }
            let mut allows = false;
            for entry in self.entries() {
                // Without the mark an inherited deny behind an allow of the file's own is out of order. Tools that sort
                // it again would change who has access, so that is left to the user.
                let inherited = u32::from((*entry).AceFlags) & INHERITED_ACE != 0;
                let allow = matches!((*entry).AceType, ALLOW | ALLOW_IF);
                if !allow && inherited && allows {
                    return Err(failed(format!(
                        "a folder above denies something that {path:?} itself allows, which cannot be kept"
                    )));
                }
                allows |= allow && !inherited;
                let sid = entry_sid(entry);
                let of_containers = allow && is_of_containers(sid);
                let mask = if of_containers {
                    keep(sid, entry_mask(entry).read())
                } else {
                    1
                };
                if mask == 0 {
                    continue;
                }
                let revision = u32::from((*self.acl).AclRevision);
                if AddAce(
                    list,
                    revision,
                    u32::MAX,
                    entry.cast(),
                    u32::from((*entry).AceSize),
                ) == 0
                {
                    return Err(bad());
                }
                let mut copy = null_mut();
                if GetAce(list, u32::from((*list).AceCount) - 1, &mut copy) == 0 {
                    return Err(bad());
                }
                if of_containers {
                    entry_mask(copy.cast()).write(mask);
                }
            }
            for index in 0..u32::from((*list).AceCount) {
                let mut entry = null_mut();
                if GetAce(list, index, &mut entry) == 0 {
                    return Err(bad());
                }
                (*entry.cast::<ACE_HEADER>()).AceFlags &= !(INHERITED_ACE as u8);
            }
            for (sid, allowed) in added {
                if AddAccessAllowedAceEx(
                    list,
                    ACL_REVISION,
                    allowed.flags,
                    allowed.mask,
                    sid.as_ptr(),
                ) == 0
                {
                    return Err(bad());
                }
            }
        }
        Ok(buffer)
    }
}

/// The SID of an entry of a type that is understood, behind its header and mask.
fn entry_sid(entry: *mut ACE_HEADER) -> PSID {
    entry.cast::<u8>().wrapping_add(8).cast()
}

/// The rights in such an entry, behind its header.
fn entry_mask(entry: *mut ACE_HEADER) -> *mut u32 {
    entry.wrapping_add(1).cast()
}

struct LocalAcl(*mut ACL);

impl Drop for LocalAcl {
    fn drop(&mut self) {
        // SAFETY: allocated by SetEntriesInAclW and freed once.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// Set the list of "path". Windows carries inheritable entries on to what is in a folder.
fn write_acl(path: &Path, list: *const ACL, protect: bool) -> Result<(), SandboxError> {
    let name = wide(path.as_os_str());
    let mut what = DACL_SECURITY_INFORMATION;
    if protect {
        what |= PROTECTED_DACL_SECURITY_INFORMATION;
    }
    // SAFETY: a NUL-terminated name and a valid list.
    let code = crate::windows_paths::retry_acl(|| unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            what,
            null_mut(),
            null_mut(),
            list,
            null(),
        )
    });
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(os_failed("cannot change the permissions of", path, code))
    }
}

/// Set the list of "path" alone and leave what is in the folder as it is.
fn write_acl_here(path: &Path, list: &LocalAcl, control: u16) -> Result<(), SandboxError> {
    let name = wide(path.as_os_str());
    // SAFETY: a descriptor on the stack that is initialized first and refers to a live list.
    let done = unsafe {
        let mut descriptor: SECURITY_DESCRIPTOR = std::mem::zeroed();
        let at: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
        let mut keep = control & SE_DACL_PROTECTED;
        if control & SE_DACL_AUTO_INHERITED != 0 {
            keep |= SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
        }
        InitializeSecurityDescriptor(at, 1) != 0
            && SetSecurityDescriptorDacl(at, 1, list.0, 0) != 0
            && SetSecurityDescriptorControl(
                at,
                SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ,
                keep,
            ) != 0
            && crate::windows_paths::retry_acl(|| {
                if SetFileSecurityW(name.as_ptr(), DACL_SECURITY_INFORMATION, at) != 0 {
                    ERROR_SUCCESS
                } else {
                    windows_sys::Win32::Foundation::GetLastError()
                }
            }) == ERROR_SUCCESS
    };
    if done {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    Err(failed(format!(
        "cannot change the permissions of {path:?}: {error}"
    )))
}

/// Whether the list of "path" itself allows all containers one of "rights". A list that cannot be read, or a file that
/// is not there, answers no. Trying to open the file is no substitute: that always asks for two rights more.
pub(crate) fn lets_all_containers(path: &Path, rights: u32) -> bool {
    let all = |sid| {
        // SAFETY: "sid" comes from a valid list.
        is_of_containers(sid)
            && unsafe { *GetSidSubAuthority(sid, 0) == 2 && *GetSidSubAuthorityCount(sid) == 2 }
    };
    FileAcl::read(path).is_ok_and(|now| {
        let entries = now.allowed_where(all);
        let here = |entry: &Allowed| entry.flags & INHERIT_ONLY_ACE == 0;
        now.has_unknown()
            || entries
                .iter()
                .any(|entry| here(entry) && entry.mask & rights != 0)
    })
}

/// One launch changes permissions at a time, because a change is a read and a write.
struct Lock(OwnedHandle);

impl Lock {
    fn take() -> Result<Self, SandboxError> {
        // For all sessions, and one for each user: another user's could not be opened.
        let user = std::env::var_os("LOCALAPPDATA").unwrap_or_default();
        let mut name = String::from(r"Global\goat2-sandbox-permissions-");
        for byte in &Sha256::digest(user.to_string_lossy().to_lowercase().as_bytes())[..8] {
            use std::fmt::Write as _;
            let _ = write!(name, "{byte:02x}");
        }
        let name = wide(name.as_ref());
        // SAFETY: a NUL-terminated name. The handle belongs to us.
        let handle = own(
            unsafe { CreateMutexW(null(), 0, name.as_ptr()) },
            "windows_files_lock",
        )?;
        // SAFETY: a live handle.
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), LOCK_WAIT_MS) } {
            // An abandoned one is ours too: every change below looks at what is there first.
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            _ => Err(failed(
                "another launch has been changing permissions for too long".to_owned(),
            )),
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: this thread holds the mutex.
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

/// What has to stay as it is in the writable folders of "policy". Folders that are missing are created empty, as on
/// Linux, so that there is something to protect.
fn protect_missing(policy: &SandboxPolicy) -> Result<WorkspaceProtection, SandboxError> {
    let protection = resolve_container_protection(policy)?;
    for entry in &protection.read_only {
        let path = &entry.path;
        match entry.state {
            ProtectedState::Present | ProtectedState::Missing(None) => {}
            ProtectedState::Missing(Some(Placeholder::EmptyDir)) => match std::fs::create_dir(path)
            {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                    return Err(failed(format!("cannot create {path:?}: {error}")));
                }
                _ => {}
            },
            ProtectedState::Missing(_) => {
                return Err(failed(format!(
                    "{path:?} is missing and cannot be protected"
                )));
            }
            ProtectedState::Link | ProtectedState::DanglingTarget => {
                return Err(failed(format!(
                    "{path:?} is or needs a link, which cannot be protected"
                )));
            }
        }
    }
    let protection = resolve_container_protection(policy)?;
    let fine = |state| {
        matches!(
            state,
            ProtectedState::Present | ProtectedState::Missing(None)
        )
    };
    match protection.read_only.iter().find(|entry| !fine(entry.state)) {
        Some(entry) => Err(failed(format!(
            "{:?} changed while it was being protected",
            entry.path
        ))),
        None => Ok(protection),
    }
}

/// Give the container of one launch the files of "policy", and answer the capabilities it has to carry.
/// "readable" tells whether a container without any capability can read a path already, and "changeable" whether it
/// can change, move or replace one.
pub(crate) fn apply(
    policy: &SandboxPolicy,
    readable: impl Fn(&Path) -> bool,
    changeable: impl Fn(&Path) -> Result<bool, SandboxError>,
) -> Result<Vec<Sid>, SandboxError> {
    let _lock = Lock::take()?;
    let refuse_open = |paths: BTreeSet<PathBuf>| {
        for path in paths {
            // The files of a git folder outside can be links, and this opens what they lead to.
            crate::windows_links::resolve(&path)?;
            if changeable(&path)? {
                return Err(failed(format!(
                    "the permissions of {path:?} let every container change it, so nothing in it can be protected"
                )));
            }
        }
        Ok(())
    };
    // Who can move a folder can put another one in its place, with control files of his own.
    let with_above = |path: &Path| path.ancestors().map(Path::to_path_buf).collect::<Vec<_>>();
    let mut open = BTreeSet::new();
    for path in policy.write_paths.iter().chain(&policy.read_paths) {
        open.extend(with_above(&real_root(path)?));
    }
    refuse_open(open)?;
    // Only now, because this creates folders.
    let protection = protect_missing(policy)?;
    let mut open: BTreeSet<PathBuf> = protection.pinned_dirs.iter().cloned().collect();
    // Nothing is changed in a git folder outside, such as the one a linked worktree shares.
    for git in &protection.git_dirs_outside {
        open.extend(with_above(git));
        let control = ["hooks", "config", "config.worktree", "info/attributes"];
        open.extend(control.map(|name| git.join(name)));
    }
    refuse_open(open)?;
    let mut write: Vec<(PathBuf, Sid)> = Vec::new();
    for path in &policy.write_paths {
        let path = real_root(path)?;
        if !write.iter().any(|(known, _)| *known == path) {
            let sid = grant("write", &path, WRITE)?;
            write.push((path, sid));
        }
    }
    let mut read: Vec<(PathBuf, Sid)> = Vec::new();
    for path in &policy.read_paths {
        let path = real_root(path)?;
        let known = read.iter().chain(&write).any(|(known, _)| *known == path);
        // What is not there cannot be read, as on the other systems.
        if !known && path.exists() && !readable(&path) {
            let sid = grant("read", &path, READ)?;
            read.push((path, sid));
        }
    }
    // Parents come first, so an outer folder never undoes an inner one.
    let carried: Vec<&Sid> = read.iter().chain(&write).map(|(_, sid)| sid).collect();
    for folder in &protection.pinned_dirs {
        pin(folder, &writers(folder, &write), &carried)?;
    }
    for entry in protection
        .read_only
        .iter()
        .filter(|entry| entry.state == ProtectedState::Present)
    {
        make_read_only(&entry.path, &writers(&entry.path, &write))?;
    }
    // Another launch may have closed these to everything that is granted on the folder above.
    for (folder, sid) in &read {
        for name in PROTECTED_NAMES {
            open_for_reading(&folder.join(name), sid)?;
        }
    }
    Ok(read.into_iter().chain(write).map(|(_, sid)| sid).collect())
}

/// Allow "mask" on "path" and everything in it, once.
fn grant(usage: &str, path: &Path, mask: u32) -> Result<Sid, SandboxError> {
    let sid = Sid::for_path(usage, path)?;
    // Windows walks the whole folder, which can take long. This second entry says that it came to the end.
    let complete = Sid::for_path(&format!("{usage}-complete"), path)?;
    let is_dir = std::fs::metadata(path)
        .map_err(|error| failed(format!("cannot look at {path:?}: {error}")))?
        .is_dir();
    let flags = if is_dir { INHERIT } else { 0 };
    let wanted = Allowed::always(mask, flags);
    let now = FileAcl::read(path)?;
    // Exactly that: a program may have made the folder, and given its next launch more.
    if now.allowed(&sid) == [wanted] && !now.allowed(&complete).is_empty() {
        return Ok(sid);
    }
    write_acl(path, now.with_entry(path, &sid, mask, flags)?.0, false)?;
    let now = FileAcl::read(path)?;
    if now.allowed(&sid) != [wanted] {
        return Err(failed(format!("{path:?} does not keep permissions")));
    }
    write_acl_here(
        path,
        &now.with_entry(path, &complete, READ_CONTROL, 0)?,
        now.control(),
    )?;
    Ok(sid)
}

/// The capabilities that may write around "path".
fn writers<'a>(path: &Path, write: &'a [(PathBuf, Sid)]) -> Vec<&'a Sid> {
    let above = write.iter().filter(|(root, _)| contains(root, path));
    above.map(|(_, sid)| sid).collect()
}

/// Keep a folder where it is. What is in it stays writable. The other capabilities that this launch carries have
/// nothing to change here, whatever a program that made the folder gave them.
fn pin(path: &Path, writers: &[&Sid], carried: &[&Sid]) -> Result<(), SandboxError> {
    let wanted = [
        Allowed::always(WRITE & !DELETE, 0),
        Allowed::always(WRITE, INHERIT | INHERIT_ONLY_ACE),
    ];
    let is_in = |sids: &[&Sid], sid| {
        // SAFETY: both are valid.
        sids.iter()
            .any(|own| unsafe { EqualSid(own.as_ptr(), sid) != 0 })
    };
    let kept = |now: &FileAcl| {
        now.is_protected()
            && !now.allows_beyond(READ, |sid| is_in(carried, sid) && !is_in(writers, sid))
            && writers.iter().all(|sid| {
                let allowed = now.allowed(sid);
                allowed.len() == wanted.len() && wanted.iter().all(|entry| allowed.contains(entry))
            })
    };
    let added: Vec<_> = writers
        .iter()
        .flat_map(|sid| wanted.map(|entry| (*sid, entry)))
        .collect();
    protect(
        path,
        |sid, mask| match (is_in(writers, sid), is_in(carried, sid)) {
            (true, _) => 0,
            (_, true) => mask & READ,
            _ => mask,
        },
        &added,
        kept,
    )
}

/// Leave reading, for "path" and everything in it. A file can come here with permissions from elsewhere, so
/// every one is looked at each time.
fn make_read_only(path: &Path, writers: &[&Sid]) -> Result<(), SandboxError> {
    let mut left = vec![(path.to_path_buf(), Place::Top)];
    while let Some((path, place)) = left.pop() {
        let top = matches!(place, Place::Top);
        match close(&path, place, writers) {
            Ok((inside, place)) => {
                left.extend(inside.into_iter().map(|path| (path, place.clone())));
            }
            // Git makes and removes files all the time.
            Err(_) if !top && is_gone(&path) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn is_gone(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// Where a walk through a protected folder is.
#[derive(Clone)]
enum Place {
    Top,
    Inside,
    /// In a workspace of its own, such as a worktree in ".claude/worktrees". Another launch may be writing there,
    /// with this capability. A program can make a folder that only looks like one, so nobody else keeps anything.
    OtherWorkspace(Rc<Sid>),
}

/// Take away writing from one file or folder, and answer what is in it and where that is.
fn close(
    path: &Path,
    place: Place,
    writers: &[&Sid],
) -> Result<(Vec<PathBuf>, Place), SandboxError> {
    let look = |error: io::Error| failed(format!("cannot look at {path:?}: {error}"));
    let meta = std::fs::symlink_metadata(path).map_err(look)?;
    // The link itself has no content, and what it leads to has permissions of its own.
    if meta.file_type().is_symlink() {
        return Ok((Vec::new(), place));
    }
    let now = FileAcl::read(path)?;
    let writable = now.lets_containers_write();
    let mut place = place;
    if matches!(place, Place::Inside) && writable && meta.is_dir() {
        let complete = Sid::for_path("write-complete", path)?;
        if !now.allowed(&complete).is_empty() {
            place = Place::OtherWorkspace(Rc::new(Sid::for_path("write", path)?));
        }
    }
    if let Place::OtherWorkspace(own) = &place {
        // SAFETY: both are valid.
        let theirs = |sid| unsafe { EqualSid(own.as_ptr(), sid) != 0 };
        let kept = |now: &FileAcl| {
            !now.allows_beyond(READ, |sid| is_of_containers(sid) && !theirs(sid))
                && !now.allows_beyond(WRITE, theirs)
        };
        protect(
            path,
            |sid, mask| mask & if theirs(sid) { WRITE } else { READ },
            &[],
            kept,
        )?;
    } else if matches!(place, Place::Top) || writable {
        let flags = if meta.is_dir() { INHERIT } else { 0 };
        let missing = writers.iter().filter(|sid| now.allowed(sid).is_empty());
        let added: Vec<_> = missing
            .map(|sid| (*sid, Allowed::always(READ, flags)))
            .collect();
        let kept = |now: &FileAcl| {
            now.is_protected()
                && !now.lets_containers_write()
                && writers.iter().all(|sid| !now.allowed(sid).is_empty())
        };
        protect(path, |_, mask| mask & READ, &added, kept)?;
    }
    let mut inside = Vec::new();
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).map_err(look)? {
            inside.push(entry.map_err(look)?.path());
        }
    }
    let below = if matches!(place, Place::Top) {
        Place::Inside
    } else {
        place
    };
    Ok((inside, below))
}

/// Let "sid" read what another launch protected.
fn open_for_reading(path: &Path, sid: &Sid) -> Result<(), SandboxError> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    let now = FileAcl::read(path)?;
    if !now.is_protected() || !now.allowed(sid).is_empty() {
        return Ok(());
    }
    let flags = if meta.is_dir() { INHERIT } else { 0 };
    write_acl(path, now.with_entry(path, sid, READ, flags)?.0, false)
}

/// Give "path" a list of its own, made by [FileAcl::rebuilt], unless it is as "kept" wants it already.
fn protect(
    path: &Path,
    keep: impl Fn(PSID, u32) -> u32,
    added: &[(&Sid, Allowed)],
    kept: impl Fn(&FileAcl) -> bool,
) -> Result<(), SandboxError> {
    let now = FileAcl::read(path)?;
    if kept(&now) {
        return Ok(());
    }
    let list = now.rebuilt(path, keep, added)?;
    write_acl(path, list.as_ptr().cast(), true)?;
    if kept(&FileAcl::read(path)?) {
        Ok(())
    } else {
        Err(failed(format!("{path:?} does not keep permissions")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program can make a folder in its workspace and mark it, and the user can move it into a protected folder.
    #[test]
    fn a_forged_mark_of_another_workspace_keeps_only_that_workspace() {
        let root = tempfile::tempdir().unwrap();
        let folder = real_root(root.path()).unwrap().join("forged");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("file"), "").unwrap();
        let own = Sid::for_path("write", &folder).unwrap();
        let complete = Sid::for_path("write-complete", &folder).unwrap();
        let other = Sid::capability("goat2.sandbox.test").unwrap();
        let all = 0x001F_01FF;
        for sid in [&own, &complete, &other] {
            let list = FileAcl::read(&folder).unwrap();
            let list = list.with_entry(&folder, sid, all, INHERIT).unwrap();
            write_acl(&folder, list.0, false).unwrap();
        }
        let mut left = vec![(folder.clone(), Place::Inside)];
        while let Some((path, place)) = left.pop() {
            let (inside, place) = close(&path, place, &[]).unwrap();
            left.extend(inside.into_iter().map(|path| (path, place.clone())));
        }
        for path in [folder.clone(), folder.join("file")] {
            let masks = |sid| {
                let entries = FileAcl::read(&path).unwrap().allowed(sid);
                entries.iter().map(|entry| entry.mask).collect::<Vec<_>>()
            };
            assert_eq!(masks(&own), [WRITE]);
            assert_eq!(masks(&complete), [READ]);
            assert_eq!(masks(&other), [READ]);
        }
    }

    #[test]
    fn a_grant_takes_back_what_a_program_added_to_it() {
        let root = tempfile::tempdir().unwrap();
        let folder = real_root(root.path()).unwrap();
        let sid = grant("write", &folder, WRITE).unwrap();
        let list = FileAcl::read(&folder).unwrap();
        let more = list
            .with_entry(&folder, &sid, 0x001F_01FF, INHERIT)
            .unwrap();
        write_acl(&folder, more.0, false).unwrap();
        grant("write", &folder, WRITE).unwrap();
        let now = FileAcl::read(&folder).unwrap();
        assert_eq!(now.allowed(&sid), [Allowed::always(WRITE, INHERIT)]);
    }

    #[test]
    fn a_folder_that_stays_is_not_moved_with_another_capability_of_the_launch() {
        let root = tempfile::tempdir().unwrap();
        let folder = real_root(root.path()).unwrap();
        let own = Sid::capability("goat2.sandbox.test.own").unwrap();
        let other = Sid::capability("goat2.sandbox.test.other").unwrap();
        let list = FileAcl::read(&folder).unwrap();
        let list = list.with_entry(&folder, &other, WRITE, INHERIT).unwrap();
        write_acl(&folder, list.0, false).unwrap();
        pin(&folder, &[&own], &[&own, &other]).unwrap();
        let now = FileAcl::read(&folder).unwrap();
        assert_eq!(now.allowed(&other), [Allowed::always(READ, INHERIT)]);
        let own = now.allowed(&own);
        assert!(
            own.contains(&Allowed::always(WRITE & !DELETE, 0)),
            "{own:?}"
        );
    }
}
