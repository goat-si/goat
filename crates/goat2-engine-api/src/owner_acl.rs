//! Windows: make the files of a private store this user's alone, prove it, and keep them pinned
//! (GOAT 2 Windows lane, durable MCP keys; review R1).
//!
//! Every step works on an open handle, never on a pathname resolved again: [Pinned::open] opens
//! with FILE_FLAG_OPEN_REPARSE_POINT (a symlink or junction is refused, never followed), the
//! security descriptor is set and read back on that handle (SetSecurityInfo / GetSecurityInfo),
//! and the handle is shared for reading and writing only, so while it is held nobody can rename
//! or delete the object (and so not put a junction or another file in its place).
//!
//! The rule extends pen's state.OwnerOnly (as goat2-mesh applies it to the control socket,
//! `crates/goat2-mesh/src/pen/control_windows.rs` `owner_only`: every ACE allows this user and
//! nobody else, no SYSTEM, no Administrators) to the exact descriptor [Verdict::Exact]: owner =
//! this user, DACL protected, exactly one ACE, ACCESS_ALLOWED for this user, FILE_ALL_ACCESS,
//! OI|CI on a folder and no flags on a file.

use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_SUCCESS,
    HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SE_FILE_OBJECT, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, GetFileInformationByHandle,
};

/// ACCESS_ALLOWED_ACE_TYPE (winnt.h).
const ACCESS_ALLOWED: u8 = 0;
/// FILE_ALL_ACCESS (winnt.h).
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
/// OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE.
const OI_CI: u8 = 0x1 | 0x2;
/// INHERITED_ACE.
const INHERITED: u8 = 0x10;
/// SE_DACL_PROTECTED (SECURITY_DESCRIPTOR_CONTROL).
const SE_DACL_PROTECTED: u16 = 0x1000;
const READ_CONTROL: u32 = 0x0002_0000;
const WRITE_DAC: u32 = 0x0004_0000;
const WRITE_OWNER: u32 = 0x0008_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x0080;
/// FILE_READ_DATA (FILE_LIST_DIRECTORY on a folder): a pin needs one data right, since Windows
/// enforces a handle's share mode only when it holds read, write or delete access.
const FILE_READ_DATA: u32 = 0x0001;
/// FILE_SHARE_READ | FILE_SHARE_WRITE: never FILE_SHARE_DELETE (no rename, no delete).
const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
const OPEN_EXISTING: u32 = 3;
const CREATE_NEW: u32 = 1;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
/// SDDL_REVISION_1.
const SDDL_REVISION: u32 = 1;
/// A pin that only reads: the descriptor, the attributes, and one data right (see FILE_READ_DATA).
const READ_ACCESS: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_READ_DATA;
/// A pin that may also set the descriptor.
const PIN_ACCESS: u32 = READ_ACCESS | WRITE_DAC | WRITE_OWNER;
/// A pin that may set the DACL only: what an owner may always do (its implied WRITE_DAC), even
/// where no entry grants it WRITE_OWNER.
const DACL_ACCESS: u32 = READ_ACCESS | WRITE_DAC;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Owner = this user, DACL protected, one ACE: allow this user FILE_ALL_ACCESS, OI|CI on a
    /// folder, no flags on a file.
    Exact,
    /// A file whose only ACE is inherited from an [Verdict::Exact] folder (owner = this user, not
    /// protected, one inherited ACE allowing this user FILE_ALL_ACCESS): what SQLite's own side
    /// files look like. Folders never qualify.
    Inherited,
    /// Anything else.
    Other,
}

/// The payload of the error [Pinned::open] and [Pinned::open_readonly] answer when the path holds
/// a symlink, a junction or the other kind. Every other error of theirs is Windows' own.
#[derive(Debug)]
pub struct WrongObject(String);

impl std::fmt::Display for WrongObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WrongObject {}

impl WrongObject {
    /// True when `err` carries this payload.
    pub fn is(err: &std::io::Error) -> bool {
        err.get_ref().is_some_and(|inner| inner.is::<WrongObject>())
    }
}

/// True when another program holds the file open or locked right now (Win32 errors 32 and 33):
/// it says nothing about who may read the file, and a later try may succeed.
pub fn is_transient_lock(err: &std::io::Error) -> bool {
    [ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION]
        .iter()
        .any(|code| err.raw_os_error() == Some(*code as i32))
}

/// An open handle on a file or folder (not a symlink or junction), shared for reading and
/// writing only: while it lives the object cannot be renamed or deleted.
pub struct Pinned {
    handle: HANDLE,
    kind: Kind,
    volume: u32,
    index: u64,
    /// Opened with WRITE_OWNER: [Pinned::make_exact] may hand the owner to this user.
    owner_settable: bool,
}

// SAFETY: a file HANDLE may be used and closed from any thread.
unsafe impl Send for Pinned {}
// SAFETY: as above; the methods only pass the handle to thread-safe Win32 calls.
unsafe impl Sync for Pinned {}

impl Drop for Pinned {
    fn drop(&mut self) {
        // SAFETY: handle came from CreateFileW and is closed once, here.
        unsafe { CloseHandle(self.handle) };
    }
}

impl std::fmt::Debug for Pinned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pinned").field("kind", &self.kind).finish()
    }
}

impl Pinned {
    /// Pin an existing `kind` at `path` with the right to change its descriptor
    /// ([Pinned::make_exact]); an error for a symlink, a junction or the other kind.
    ///
    /// Where no entry grants this user WRITE_OWNER (a folder it made under a parent that grants
    /// it Modify only, as a sandbox account's temp folder), the pin keeps the owner's implied
    /// right to set the DACL: [Pinned::make_exact] then still works on what this user owns.
    pub fn open(path: &Path, kind: Kind) -> std::io::Result<Pinned> {
        match Self::open_with(path, kind, PIN_ACCESS) {
            Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
                Self::open_dacl_only(path, kind).map_err(|_| err)
            }
            other => other,
        }
    }

    /// The pin [Pinned::open] falls back to: the DACL may be set, the owner may not.
    fn open_dacl_only(path: &Path, kind: Kind) -> std::io::Result<Pinned> {
        let mut pinned = Self::open_with(path, kind, DACL_ACCESS)?;
        pinned.owner_settable = false;
        Ok(pinned)
    }

    /// Pin an existing `kind` that is only checked, never changed (a data dir, a folder that
    /// already reads back exact): no right to change its descriptor needed.
    pub fn open_readonly(path: &Path, kind: Kind) -> std::io::Result<Pinned> {
        Self::open_with(path, kind, READ_ACCESS)
    }

    fn open_with(path: &Path, kind: Kind, access: u32) -> std::io::Result<Pinned> {
        let wide = wide(path);
        // SAFETY: wide is NUL-terminated; no security attributes, no template.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                SHARE_READ_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        Self::adopt(handle, path, kind)
    }

    /// Create `path` as a new `kind` with the exact descriptor already in place (no moment
    /// with anyone else's entries), pin it and verify it. An error when it exists.
    pub fn create(path: &Path, kind: Kind) -> std::io::Result<Pinned> {
        let sd = exact_sd(kind)?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: 0,
        };
        let wide = wide(path);
        let pinned = match kind {
            Kind::Dir => {
                // SAFETY: wide is NUL-terminated; sa and its descriptor live across the call.
                if unsafe { CreateDirectoryW(wide.as_ptr(), &sa) } == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Self::open(path, Kind::Dir)?
            }
            Kind::File => {
                // SAFETY: as above; CREATE_NEW fails when anything exists at path.
                let handle = unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        PIN_ACCESS,
                        SHARE_READ_WRITE,
                        &sa,
                        CREATE_NEW,
                        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                        std::ptr::null_mut(),
                    )
                };
                Self::adopt(handle, path, Kind::File)?
            }
        };
        if pinned.verdict()? != Verdict::Exact {
            return Err(not_private(path));
        }
        Ok(pinned)
    }

    fn adopt(handle: HANDLE, path: &Path, kind: Kind) -> std::io::Result<Pinned> {
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        // Owned from here: dropped (closed) on every early return.
        let mut pinned = Pinned {
            handle,
            kind,
            volume: 0,
            index: 0,
            owner_settable: true,
        };
        // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is valid; handle is open.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: handle is open; info is a valid out pointer.
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other(WrongObject(format!(
                "{} is a symlink or junction",
                path.display()
            ))));
        }
        let actual = if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            Kind::Dir
        } else {
            Kind::File
        };
        if actual != kind {
            return Err(std::io::Error::other(WrongObject(format!(
                "{} is not a {}",
                path.display(),
                if kind == Kind::Dir { "folder" } else { "file" }
            ))));
        }
        pinned.volume = info.dwVolumeSerialNumber;
        pinned.index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Ok(pinned)
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// True when both pins hold the same file or folder (volume serial + file index).
    pub fn same_object(&self, other: &Pinned) -> bool {
        self.volume == other.volume && self.index == other.index
    }

    /// True when `file` (another handle, e.g. a std write handle) holds the pinned object.
    pub fn same_file(&self, file: &std::fs::File) -> std::io::Result<bool> {
        use std::os::windows::io::AsRawHandle as _;
        // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is valid; the handle is open.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: file's handle is open for the call; info is a valid out pointer.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Ok(self.volume == info.dwVolumeSerialNumber && self.index == index)
    }

    /// The pinned object's owner and DACL, read on the handle.
    fn descriptor(&self) -> std::io::Result<LocalSd> {
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: handle is open with READ_CONTROL; the out pointer is valid; sd is freed by
        // LocalSd. The owner and DACL pointers are not requested here (read from sd later).
        let err = unsafe {
            GetSecurityInfo(
                self.handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if err != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(err as i32));
        }
        Ok(LocalSd(sd))
    }

    /// The [Verdict] on the pinned object's descriptor.
    pub fn verdict(&self) -> std::io::Result<Verdict> {
        let user = TokenUser::current()?;
        let sd = self.descriptor()?;
        classify(sd.0, user.sid(), self.kind)
    }

    /// True for a file that is this user's alone even where [Pinned::verdict] says
    /// [Verdict::Other] because its descriptor is shaped differently: owner = this user, and a
    /// DACL of one or more entries that all allow this user (inherited or not, protected or not)
    /// and together give full control. Any other account, a deny entry, an entry of a type this
    /// does not read, and a missing or empty DACL answer false; so does a folder.
    pub fn is_strictly_owner_only_file(&self) -> std::io::Result<bool> {
        let user = TokenUser::current()?;
        let sd = self.descriptor()?;
        Ok(self.kind == Kind::File && owner_only_departure(sd.0, user.sid())?.is_none())
    }

    /// [Pinned::is_strictly_owner_only_file], where the owner may also be Administrators: Windows
    /// makes that group the owner of what an elevated process creates, so SQLite's side files get it
    /// when GOAT runs elevated (#7004). An owner may always change the entries, but an administrator
    /// can take over any file anyway ([Pinned::foreign_writer] trusts the group too). The entries
    /// themselves must name this user alone. Only for a file in a folder that is
    /// [Verdict::Exact], where no other account can have put it.
    pub fn is_owner_only_file_of_user_or_admins(&self) -> std::io::Result<bool> {
        let user = TokenUser::current()?;
        let sd = self.descriptor()?;
        Ok(self.kind == Kind::File && names_only_user(sd.0, user.sid())?)
    }

    /// The pinned object's owner and entries as one line for a log, with the first reason it is
    /// not this user's alone (`reason=none` when nothing departs). At most eight entries.
    pub fn describe_acl(&self) -> std::io::Result<String> {
        let user = TokenUser::current()?;
        let sd = self.descriptor()?;
        describe(sd.0, user.sid(), self.kind)
    }

    /// The first account other than this user, SYSTEM and Administrators that may change the pinned object (write
    /// its data, add, delete or rename what it holds, delete it, or change its descriptor or owner), as a SID string;
    /// None when only those three may. This is OpenSSH for Windows' rule for the files it reads
    /// (contrib/win32/win32compat/w32-sshfileperm.c), applied here to folders too. An owner outside the three, a
    /// missing DACL and an allow entry of a kind this does not read count as such an account. Deny entries are not
    /// credited, so the answer errs towards Some.
    pub fn foreign_writer(&self) -> std::io::Result<Option<String>> {
        let user = TokenUser::current()?;
        let sd = self.descriptor()?;
        foreign_writer_of(sd.0, user.sid())
    }

    /// Replace owner and DACL on the handle with the exact descriptor, then verify it. An object
    /// this user already owns keeps its owner and gets the DACL only, which needs no WRITE_OWNER.
    pub fn make_exact(&self) -> std::io::Result<()> {
        let sd = exact_sd(self.kind)?;
        let mut owner: PSID = std::ptr::null_mut();
        let mut defaulted = 0;
        let mut present = 0;
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: sd is a valid self-relative descriptor; the out pointers point into it.
        let ok = unsafe {
            GetSecurityDescriptorOwner(sd.0, &mut owner, &mut defaulted) != 0
                && GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted) != 0
        };
        if !ok || owner.is_null() || dacl.is_null() {
            return Err(std::io::Error::other(
                "the owner-only descriptor is malformed",
            ));
        }
        let owned = self.owned_by_this_user()?;
        if !owned && !self.owner_settable {
            return Err(std::io::Error::from_raw_os_error(
                ERROR_ACCESS_DENIED as i32,
            ));
        }
        let (info, owner) = if owned {
            (
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
            )
        } else {
            (
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                owner,
            )
        };
        // SAFETY: handle is open with WRITE_DAC (and WRITE_OWNER whenever the owner is set);
        // owner and dacl live in sd.
        let err = unsafe {
            SetSecurityInfo(
                self.handle,
                SE_FILE_OBJECT,
                info,
                owner,
                std::ptr::null_mut(),
                dacl,
                std::ptr::null(),
            )
        };
        if err != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(err as i32));
        }
        if self.verdict()? != Verdict::Exact {
            return Err(std::io::Error::other(
                "the descriptor did not read back as owner-only",
            ));
        }
        Ok(())
    }

    /// True when the pinned object's owner is this process's user, read on the handle.
    fn owned_by_this_user(&self) -> std::io::Result<bool> {
        let user = TokenUser::current()?;
        let mut owner: PSID = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: handle is open with READ_CONTROL; owner points into sd, which LocalSd frees.
        let err = unsafe {
            GetSecurityInfo(
                self.handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if err != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(err as i32));
        }
        let _sd = LocalSd(sd);
        // SAFETY: owner, when set, points into sd (alive here); user's SID is valid.
        Ok(!owner.is_null() && unsafe { EqualSid(owner, user.sid()) } != 0)
    }
}

/// True when `path` (not a symlink or junction) is this user's alone: [Verdict::Exact], or
/// [Verdict::Inherited] for a file.
pub fn is_owner_only(path: &Path) -> std::io::Result<bool> {
    let kind = if std::fs::symlink_metadata(path)?.is_dir() {
        Kind::Dir
    } else {
        Kind::File
    };
    let pinned = match Pinned::open_readonly(path, kind) {
        Ok(pinned) => pinned,
        Err(_) if is_reparse(path)? => return Ok(false),
        Err(err) => return Err(err),
    };
    Ok(match pinned.verdict()? {
        Verdict::Exact => true,
        Verdict::Inherited => kind == Kind::File,
        Verdict::Other => false,
    })
}

/// This process's user SID as text (S-1-5-21-...), read from its token.
pub fn current_user_sid() -> std::io::Result<String> {
    TokenUser::current()?.sid_string()
}

fn is_reparse(path: &Path) -> std::io::Result<bool> {
    use std::os::windows::fs::MetadataExt as _;
    let meta = std::fs::symlink_metadata(path)?;
    Ok(meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

/// Rights that change a file or folder (winnt.h): FILE_WRITE_DATA/ADD_FILE, FILE_APPEND_DATA/ADD_SUBDIRECTORY,
/// FILE_WRITE_EA, FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, DELETE, WRITE_DAC, WRITE_OWNER, GENERIC_ALL,
/// GENERIC_WRITE, MAXIMUM_ALLOWED.
const CHANGE_RIGHTS: u32 = 0x2
    | 0x4
    | 0x10
    | 0x40
    | 0x100
    | 0x0001_0000
    | WRITE_DAC
    | WRITE_OWNER
    | 0x1000_0000
    | 0x4000_0000
    | 0x0200_0000;
/// INHERIT_ONLY_ACE: the entry applies to children only.
const INHERIT_ONLY: u8 = 0x08;
/// ACCESS_DENIED_ACE_TYPE, ACCESS_DENIED_OBJECT_ACE_TYPE, ACCESS_DENIED_CALLBACK_ACE_TYPE,
/// ACCESS_DENIED_CALLBACK_OBJECT_ACE_TYPE.
const DENY_TYPES: [u8; 4] = [1, 6, 10, 12];

/// [Pinned::foreign_writer] for one descriptor; pure, so each case is testable.
fn foreign_writer_of(sd: PSECURITY_DESCRIPTOR, user: PSID) -> std::io::Result<Option<String>> {
    let system = sddl_sid("SY")?;
    let admins = sddl_sid("BA")?;
    // SAFETY: each SID is valid for the call.
    let trusted = |sid: PSID| unsafe {
        EqualSid(sid, user) != 0
            || EqualSid(sid, system.sid()) != 0
            || EqualSid(sid, admins.sid()) != 0
    };
    let mut owner: PSID = std::ptr::null_mut();
    let mut defaulted = 0;
    let mut present = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: sd is a valid descriptor for the duration; the out pointers are valid.
    let ok = unsafe {
        GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) != 0
            && GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) != 0
    };
    if !ok {
        return Err(std::io::Error::last_os_error());
    }
    if owner.is_null() {
        return Ok(Some("no owner".into()));
    }
    if !trusted(owner) {
        return Ok(Some(sid_text(owner)?));
    }
    if present == 0 || dacl.is_null() {
        return Ok(Some("S-1-1-0 (no DACL: everyone)".into()));
    }
    // SAFETY: dacl is a valid ACL inside sd.
    let count = unsafe { (*dacl).AceCount };
    for index in 0..u32::from(count) {
        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: index < AceCount; GetAce points ace into the ACL.
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: every ACE starts with an ACE_HEADER.
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if header.AceFlags & INHERIT_ONLY != 0 || DENY_TYPES.contains(&header.AceType) {
            continue;
        }
        if header.AceType != ACCESS_ALLOWED {
            return Ok(Some(format!("an access entry of type {}", header.AceType)));
        }
        let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: an ACCESS_ALLOWED ACE is an ACCESS_ALLOWED_ACE whose SID starts at SidStart.
        let (sid, mask): (PSID, u32) =
            unsafe { ((&raw mut (*allowed).SidStart).cast(), (*allowed).Mask) };
        if mask & CHANGE_RIGHTS != 0 && !trusted(sid) {
            return Ok(Some(sid_text(sid)?));
        }
    }
    Ok(None)
}

/// A well-known SID from its SDDL alias (SY, BA), kept in a LocalAlloc'd buffer.
struct LocalSid(PSID);

impl LocalSid {
    fn sid(&self) -> PSID {
        self.0
    }
}

impl Drop for LocalSid {
    fn drop(&mut self) {
        // SAFETY: allocated by ConvertStringSidToSidW, freed once here.
        unsafe { LocalFree(self.0) };
    }
}

fn sddl_sid(alias: &str) -> std::io::Result<LocalSid> {
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    let wide: Vec<u16> = alias.encode_utf16().chain(Some(0)).collect();
    let mut sid: PSID = std::ptr::null_mut();
    // SAFETY: wide is NUL-terminated; sid receives a LocalAlloc'd SID.
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(LocalSid(sid))
}

/// A SID as text (S-1-...).
fn sid_text(sid: PSID) -> std::io::Result<String> {
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: sid is valid; text receives a LocalAlloc'd NUL-terminated string.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: text is NUL-terminated; it is read up to the NUL, then freed once.
    Ok(unsafe {
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        s
    })
}

/// The verdict for one descriptor (see [Verdict]); pure, so every departure is testable.
fn classify(sd: PSECURITY_DESCRIPTOR, user: PSID, kind: Kind) -> std::io::Result<Verdict> {
    let mut owner: PSID = std::ptr::null_mut();
    let mut defaulted = 0;
    let mut control = 0u16;
    let mut revision = 0u32;
    let mut present = 0;
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: sd is a valid descriptor for the duration; the out pointers are valid.
    let ok = unsafe {
        GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) != 0
            && GetSecurityDescriptorControl(sd, &mut control, &mut revision) != 0
            && GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) != 0
    };
    if !ok {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: owner, when set, points into sd; user is a valid SID.
    if owner.is_null() || unsafe { EqualSid(owner, user) } == 0 {
        return Ok(Verdict::Other);
    }
    // A missing DACL grants everyone everything.
    if present == 0 || dacl.is_null() {
        return Ok(Verdict::Other);
    }
    // SAFETY: dacl is a valid ACL inside sd.
    if unsafe { (*dacl).AceCount } != 1 {
        return Ok(Verdict::Other);
    }
    let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: index 0 < AceCount; GetAce points ace into the ACL.
    if unsafe { GetAce(dacl, 0, &mut ace) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: every ACE starts with an ACE_HEADER; an ACCESS_ALLOWED one is an
    // ACCESS_ALLOWED_ACE whose SID starts at SidStart.
    let (allowed_user, flags, mask) = unsafe {
        let header = &*ace.cast::<ACE_HEADER>();
        if header.AceType != ACCESS_ALLOWED {
            return Ok(Verdict::Other);
        }
        let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
        (
            EqualSid((&raw mut (*allowed).SidStart).cast(), user) != 0,
            header.AceFlags,
            (*allowed).Mask,
        )
    };
    if !allowed_user || mask != FILE_ALL_ACCESS {
        return Ok(Verdict::Other);
    }
    let protected = control & SE_DACL_PROTECTED != 0;
    Ok(match (kind, protected, flags) {
        (Kind::Dir, true, OI_CI) => Verdict::Exact,
        (Kind::File, true, 0) => Verdict::Exact,
        (Kind::File, false, INHERITED) => Verdict::Inherited,
        _ => Verdict::Other,
    })
}

/// What the owner-only rule and [describe] read of a descriptor; the pointers point into it.
struct Parts {
    owner: PSID,
    control: u16,
    /// Null when the descriptor has no DACL.
    dacl: *mut ACL,
    count: u32,
}

fn parts(sd: PSECURITY_DESCRIPTOR) -> std::io::Result<Parts> {
    let (mut owner, mut defaulted): (PSID, _) = (std::ptr::null_mut(), 0);
    let (mut control, mut revision, mut present) = (0u16, 0u32, 0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: sd is a valid descriptor for the duration; the out pointers are valid.
    let ok = unsafe {
        GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) != 0
            && GetSecurityDescriptorControl(sd, &mut control, &mut revision) != 0
            && GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) != 0
    };
    if !ok {
        return Err(std::io::Error::last_os_error());
    }
    if present == 0 {
        dacl = std::ptr::null_mut();
    }
    let count = if dacl.is_null() {
        0
    } else {
        // SAFETY: dacl is a valid ACL inside sd.
        u32::from(unsafe { (*dacl).AceCount })
    };
    Ok(Parts {
        owner,
        control,
        dacl,
        count,
    })
}

/// One DACL entry.
struct Entry {
    kind: u8,
    flags: u8,
    mask: u32,
    /// None for an entry type whose SID is not at SidStart (an object entry, say).
    sid: Option<PSID>,
}

/// The entry types laid out as ACCESS_ALLOWED_ACE (winnt.h): allow, deny, audit, and the allow
/// and deny callback types.
const SID_AT_START: [u8; 5] = [0, 1, 2, 9, 10];

/// Entry `index` of `parts`' DACL (`index` < `parts.count`).
fn entry(parts: &Parts, index: u32) -> std::io::Result<Entry> {
    let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a counted entry means the DACL is set; GetAce points ace into it.
    if unsafe { GetAce(parts.dacl, index, &mut ace) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: every ACE starts with an ACE_HEADER.
    let header = unsafe { &*ace.cast::<ACE_HEADER>() };
    let (kind, flags) = (header.AceType, header.AceFlags);
    let mut entry = Entry {
        kind,
        flags,
        mask: 0,
        sid: None,
    };
    if usize::from(header.AceSize) >= std::mem::size_of::<ACCESS_ALLOWED_ACE>() {
        let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: the entry is long enough, and every type keeps its mask after the header.
        entry.mask = unsafe { (*ace).Mask };
        if SID_AT_START.contains(&kind) {
            // SAFETY: these types have ACCESS_ALLOWED_ACE's layout.
            entry.sid = Some(unsafe { &raw mut (*ace).SidStart }.cast());
        }
    }
    Ok(entry)
}

const OWNER_MISMATCH: &str = "owner_mismatch";

/// Why the descriptor is not this user's alone ([Pinned::is_strictly_owner_only_file]); None when
/// it is. Pure, so every departure is testable.
fn owner_only_departure(
    sd: PSECURITY_DESCRIPTOR,
    user: PSID,
) -> std::io::Result<Option<&'static str>> {
    let parts = parts(sd)?;
    if parts.owner.is_null() {
        return Ok(Some("no_owner"));
    }
    // SAFETY: owner points into sd; user is a valid SID.
    if unsafe { EqualSid(parts.owner, user) } == 0 {
        return Ok(Some(OWNER_MISMATCH));
    }
    dacl_departure(&parts, user)
}

/// [Pinned::is_owner_only_file_of_user_or_admins] for one descriptor; pure, so each case is testable.
fn names_only_user(sd: PSECURITY_DESCRIPTOR, user: PSID) -> std::io::Result<bool> {
    let departure = match owner_only_departure(sd, user)? {
        Some(OWNER_MISMATCH) => {
            let parts = parts(sd)?;
            let admins = sddl_sid("BA")?;
            // SAFETY: the owner is set (else the departure is no_owner) and points into sd.
            if unsafe { EqualSid(parts.owner, admins.sid()) } == 0 {
                return Ok(false);
            }
            dacl_departure(&parts, user)?
        }
        other => other,
    };
    Ok(departure.is_none())
}

/// The DACL half of [owner_only_departure].
fn dacl_departure(parts: &Parts, user: PSID) -> std::io::Result<Option<&'static str>> {
    /// GENERIC_ALL (winnt.h): full control, before Windows maps it to the file rights.
    const GENERIC_ALL: u32 = 0x1000_0000;
    if parts.dacl.is_null() {
        return Ok(Some("no_dacl"));
    }
    if parts.count == 0 {
        return Ok(Some("empty_dacl"));
    }
    let mut granted = 0;
    for index in 0..parts.count {
        let entry = entry(parts, index)?;
        if DENY_TYPES.contains(&entry.kind) {
            return Ok(Some("deny_entry"));
        }
        let (ACCESS_ALLOWED, Some(sid)) = (entry.kind, entry.sid) else {
            return Ok(Some("unknown_entry"));
        };
        // SAFETY: sid points into the descriptor; user is a valid SID.
        if unsafe { EqualSid(sid, user) } == 0 {
            return Ok(Some("foreign_account"));
        }
        if entry.flags & !(INHERITED | OI_CI) != 0 {
            return Ok(Some("entry_flags"));
        }
        if entry.mask == 0 || entry.mask & !(FILE_ALL_ACCESS | GENERIC_ALL) != 0 {
            return Ok(Some("entry_mask"));
        }
        granted |= entry.mask;
    }
    let full = granted & GENERIC_ALL != 0 || granted == FILE_ALL_ACCESS;
    Ok((!full).then_some("partial_access"))
}

/// [Pinned::describe_acl] for one descriptor.
fn describe(sd: PSECURITY_DESCRIPTOR, user: PSID, kind: Kind) -> std::io::Result<String> {
    const SHOWN: u32 = 8;
    let parts = parts(sd)?;
    let reason = match owner_only_departure(sd, user)? {
        Some(reason) => reason,
        None if classify(sd, user, kind)? == Verdict::Other => "not_exact",
        None => "none",
    };
    let owner = if parts.owner.is_null() {
        "none".to_owned()
    } else {
        sid_text(parts.owner)?
    };
    let mut out = format!(
        "reason={reason} owner={owner} expected_user={} control={:#06x} protected={} dacl={} ace_count={}",
        sid_text(user)?,
        parts.control,
        parts.control & SE_DACL_PROTECTED != 0,
        if parts.dacl.is_null() {
            "missing"
        } else {
            "present"
        },
        parts.count,
    );
    for index in 0..parts.count.min(SHOWN) {
        let entry = entry(&parts, index)?;
        let sid = match entry.sid {
            Some(sid) => sid_text(sid)?,
            None => "unread".to_owned(),
        };
        out.push_str(&format!(
            " ace{index}=(type={} flags={:#04x} mask={:#010x} sid={sid})",
            entry.kind, entry.flags, entry.mask
        ));
    }
    if parts.count > SHOWN {
        out.push_str(&format!(" more_aces={}", parts.count - SHOWN));
    }
    Ok(out)
}

/// A descriptor allocated by Windows with LocalAlloc.
struct LocalSd(PSECURITY_DESCRIPTOR);

impl Drop for LocalSd {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by the Win32 call that filled it, freed once here.
            unsafe { LocalFree(self.0) };
        }
    }
}

/// The exact descriptor for `kind`: owner this user, protected DACL with one ACE allowing this
/// user FILE_ALL_ACCESS (OI|CI on a folder).
fn exact_sd(kind: Kind) -> std::io::Result<LocalSd> {
    let sid = TokenUser::current()?.sid_string()?;
    let flags = if kind == Kind::Dir { "OICI" } else { "" };
    sddl(&format!("O:{sid}D:P(A;{flags};FA;;;{sid})"))
}

fn sddl(text: &str) -> std::io::Result<LocalSd> {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: wide is NUL-terminated; sd receives a LocalAlloc'd descriptor (freed by LocalSd).
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(LocalSd(sd))
}

fn not_private(path: &Path) -> std::io::Error {
    std::io::Error::other(format!("{} is not private to this user", path.display()))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// This process's TOKEN_USER, kept in an 8-byte aligned buffer (as goat2-mesh's pen control).
struct TokenUser {
    buf: Vec<u64>,
}

impl TokenUser {
    fn current() -> std::io::Result<TokenUser> {
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_QUERY, TokenUser as TokenUserClass,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handle of the current process needs no closing; token is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut len = 0u32;
        // SAFETY: a size query with no buffer; it fails with ERROR_INSUFFICIENT_BUFFER and sets len.
        unsafe { GetTokenInformation(token, TokenUserClass, std::ptr::null_mut(), 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: buf holds at least len bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUserClass,
                buf.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        };
        let err = std::io::Error::last_os_error();
        // SAFETY: token came from OpenProcessToken above.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(err);
        }
        Ok(TokenUser { buf })
    }

    fn sid(&self) -> PSID {
        // SAFETY: buf holds the TOKEN_USER GetTokenInformation wrote; its SID points into buf.
        unsafe {
            (*self
                .buf
                .as_ptr()
                .cast::<windows_sys::Win32::Security::TOKEN_USER>())
            .User
            .Sid
        }
    }

    /// The SID as text (S-1-5-21-...), for SDDL.
    fn sid_string(&self) -> std::io::Result<String> {
        sid_text(self.sid())
    }
}

#[path = "owner_acl_history.rs"]
mod history;

#[cfg(test)]
#[path = "owner_acl_tests.rs"]
mod tests;
