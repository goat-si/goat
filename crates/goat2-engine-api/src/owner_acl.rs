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
    CloseHandle, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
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

/// An open handle on a file or folder (not a symlink or junction), shared for reading and
/// writing only: while it lives the object cannot be renamed or deleted.
pub struct Pinned {
    handle: HANDLE,
    kind: Kind,
    volume: u32,
    index: u64,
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
    pub fn open(path: &Path, kind: Kind) -> std::io::Result<Pinned> {
        Self::open_with(path, kind, PIN_ACCESS)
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
        };
        // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is valid; handle is open.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: handle is open; info is a valid out pointer.
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other(format!(
                "{} is a symlink or junction",
                path.display()
            )));
        }
        let actual = if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            Kind::Dir
        } else {
            Kind::File
        };
        if actual != kind {
            return Err(std::io::Error::other(format!(
                "{} is not a {}",
                path.display(),
                if kind == Kind::Dir { "folder" } else { "file" }
            )));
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

    /// The pinned object's descriptor, read on the handle.
    pub fn verdict(&self) -> std::io::Result<Verdict> {
        let user = TokenUser::current()?;
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: handle is open with READ_CONTROL; the out pointer is valid; sd is freed by
        // LocalSd. The owner and DACL pointers are not requested here (read from sd below).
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
        let sd = LocalSd(sd);
        classify(sd.0, user.sid(), self.kind)
    }

    /// The first account other than this user, SYSTEM and Administrators that may change the pinned object (write
    /// its data, add, delete or rename what it holds, delete it, or change its descriptor or owner), as a SID string;
    /// None when only those three may. This is OpenSSH for Windows' rule for the files it reads
    /// (contrib/win32/win32compat/w32-sshfileperm.c), applied here to folders too. An owner outside the three, a
    /// missing DACL and an allow entry of a kind this does not read count as such an account. Deny entries are not
    /// credited, so the answer errs towards Some.
    pub fn foreign_writer(&self) -> std::io::Result<Option<String>> {
        let user = TokenUser::current()?;
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: as in [Pinned::verdict].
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
        let sd = LocalSd(sd);
        foreign_writer_of(sd.0, user.sid())
    }

    /// Replace owner and DACL on the handle with the exact descriptor, then verify it.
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
        // SAFETY: handle is open with WRITE_DAC | WRITE_OWNER; owner and dacl live in sd.
        let err = unsafe {
            SetSecurityInfo(
                self.handle,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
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
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: the SID is valid; text receives a LocalAlloc'd NUL-terminated string.
        if unsafe { ConvertSidToStringSidW(self.sid(), &mut text) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: text is NUL-terminated; it is read up to the NUL, then freed once.
        let out = unsafe {
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            s
        };
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icacls(path: &Path, args: &[&str]) {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls {args:?} failed");
    }

    /// This user's SID (S-1-5-21-...), read with whoami (independent of this module).
    fn user_sid() -> String {
        let out = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        text.trim()
            .rsplit(',')
            .next()
            .unwrap()
            .trim_matches('"')
            .to_string()
    }

    fn verdict_of(text: &str, kind: Kind) -> Verdict {
        let sd = sddl(text).unwrap();
        let user = TokenUser::current().unwrap();
        classify(sd.0, user.sid(), kind).unwrap()
    }

    /// R1 P2: the pure rule, one departure at a time (owner, protection, ACE count, type, SID,
    /// mask, inheritance flags), on descriptors built from SDDL.
    #[test]
    fn the_rule_accepts_only_the_exact_descriptor() {
        let me = user_sid();
        let exact_dir = format!("O:{me}D:P(A;OICI;FA;;;{me})");
        let exact_file = format!("O:{me}D:P(A;;FA;;;{me})");
        assert_eq!(verdict_of(&exact_dir, Kind::Dir), Verdict::Exact);
        assert_eq!(verdict_of(&exact_file, Kind::File), Verdict::Exact);
        let other = [
            (
                format!("O:WDD:P(A;OICI;FA;;;{me})"),
                Kind::Dir,
                "owner Everyone",
            ),
            (
                format!("O:BAD:P(A;;FA;;;{me})"),
                Kind::File,
                "owner Administrators",
            ),
            (
                format!("O:{me}D:(A;OICI;FA;;;{me})"),
                Kind::Dir,
                "not protected",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})"),
                Kind::File,
                "file not protected",
            ),
            (
                format!("O:{me}D:P(A;OICI;FA;;;{me})(A;OICI;FA;;;SY)"),
                Kind::Dir,
                "a second ACE (SYSTEM)",
            ),
            (
                format!("O:{me}D:P(A;OICI;FA;;;{me})(A;;FR;;;{me})"),
                Kind::Dir,
                "a second ACE for this user",
            ),
            (
                format!("O:{me}D:P(A;OICI;FA;;;WD)"),
                Kind::Dir,
                "ACE for Everyone",
            ),
            (
                format!("O:{me}D:P(D;OICI;FA;;;{me})"),
                Kind::Dir,
                "deny ACE",
            ),
            (
                format!("O:{me}D:P(A;OICI;FR;;;{me})"),
                Kind::Dir,
                "read only",
            ),
            (
                format!("O:{me}D:P(A;OICI;GA;;;{me})"),
                Kind::Dir,
                "generic mask",
            ),
            (
                format!("O:{me}D:P(A;;FA;;;{me})"),
                Kind::Dir,
                "folder without OI|CI",
            ),
            (
                format!("O:{me}D:P(A;OI;FA;;;{me})"),
                Kind::Dir,
                "folder with OI only",
            ),
            (
                format!("O:{me}D:P(A;OICI;FA;;;{me})"),
                Kind::File,
                "file with OI|CI",
            ),
            (
                format!("O:{me}D:(A;ID;FA;;;{me})"),
                Kind::Dir,
                "inherited folder",
            ),
            (
                format!("O:{me}D:P(A;ID;FA;;;{me})"),
                Kind::File,
                "inherited but protected",
            ),
            (format!("O:{me}D:"), Kind::Dir, "empty DACL"),
            (format!("O:{me}"), Kind::Dir, "no DACL"),
        ];
        for (text, kind, why) in other {
            assert_eq!(verdict_of(&text, kind), Verdict::Other, "{why}: {text}");
        }
        assert_eq!(
            verdict_of(&format!("O:{me}D:(A;ID;FA;;;{me})"), Kind::File),
            Verdict::Inherited
        );
    }

    /// icacls' own view of a path, for failure messages.
    fn shown(path: &Path) -> String {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn writer_of(text: &str) -> Option<String> {
        let sd = sddl(text).unwrap();
        let user = TokenUser::current().unwrap();
        foreign_writer_of(sd.0, user.sid()).unwrap()
    }

    /// OpenSSH for Windows' rule: only this user, SYSTEM and Administrators may own or change the object.
    #[test]
    fn foreign_writers_are_named_and_the_three_trusted_accounts_are_not() {
        let me = user_sid();
        for (text, why) in [
            (format!("O:{me}D:P(A;;FA;;;{me})"), "exact"),
            (
                format!("O:{me}D:(A;ID;FA;;;{me})(A;ID;FA;;;SY)(A;ID;FA;;;BA)"),
                "a normal profile folder",
            ),
            (format!("O:BAD:(A;;FA;;;{me})"), "owned by Administrators"),
            (format!("O:SYD:(A;;FA;;;{me})"), "owned by SYSTEM"),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;;FR;;;WD)"),
                "Everyone may read",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;OICIIO;FA;;;CO)"),
                "inherit-only CREATOR OWNER",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;OICIIO;FA;;;WD)"),
                "inherit-only Everyone",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(D;;FA;;;WD)"),
                "a deny entry",
            ),
        ] {
            assert_eq!(writer_of(&text), None, "{why}: {text}");
        }
        for (text, who, why) in [
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;;0x1301bf;;;WD)"),
                "S-1-1-0",
                "Everyone may modify",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;ID;FW;;;BU)"),
                "S-1-5-32-545",
                "Users may write",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;;0x40;;;WD)"),
                "S-1-1-0",
                "Everyone may delete children",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;;SD;;;WD)"),
                "S-1-1-0",
                "Everyone may delete",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;;WD;;;WD)"),
                "S-1-1-0",
                "Everyone may change the DACL",
            ),
            (
                format!("O:{me}D:(A;;FA;;;{me})(A;;GW;;;WD)"),
                "S-1-1-0",
                "generic write",
            ),
            (
                format!("O:WDD:(A;;FA;;;{me})"),
                "S-1-1-0",
                "owned by Everyone",
            ),
        ] {
            assert_eq!(writer_of(&text).as_deref(), Some(who), "{why}: {text}");
        }
        assert!(writer_of(&format!("O:{me}")).is_some(), "no DACL");
    }

    /// The same rule read on a real folder's handle.
    #[test]
    fn foreign_writer_reads_a_real_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("d");
        drop(Pinned::create(&dir, Kind::Dir).unwrap());
        assert_eq!(
            Pinned::open_readonly(&dir, Kind::Dir)
                .unwrap()
                .foreign_writer()
                .unwrap(),
            None
        );
        icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)M"]);
        assert_eq!(
            Pinned::open_readonly(&dir, Kind::Dir)
                .unwrap()
                .foreign_writer()
                .unwrap()
                .as_deref(),
            Some("S-1-1-0"),
            "{}",
            shown(&dir)
        );
    }

    /// R1 P2: the same rule on real folders. Each starts exact (created by [Pinned::create],
    /// checked) and gets one change made with icacls, independent of this module.
    #[test]
    fn each_departure_from_the_exact_entry_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let sid = user_sid();
        let exact = |name: &str| {
            let dir = root.path().join(name);
            drop(Pinned::create(&dir, Kind::Dir).unwrap());
            assert!(is_owner_only(&dir).unwrap(), "control: {}", shown(&dir));
            dir
        };
        let refused = |dir: &Path, why: &str| {
            assert!(!is_owner_only(dir).unwrap(), "{why}: {}", shown(dir));
        };
        let no_inherit = exact("no-inherit");
        icacls(&no_inherit, &["/grant:r", &format!("*{sid}:F")]);
        refused(&no_inherit, "entry without OI|CI");
        let partial = exact("partial");
        icacls(&partial, &["/grant:r", &format!("*{sid}:(OI)(CI)R")]);
        refused(&partial, "less than full control");
        let two = exact("two");
        icacls(&two, &["/grant", &format!("*{sid}:(RD)")]);
        refused(&two, "two entries");
        let everyone = exact("everyone");
        icacls(&everyone, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        refused(&everyone, "an entry for Everyone");
        let unprotected = exact("unprotected");
        icacls(&unprotected, &["/inheritance:e"]);
        refused(&unprotected, "inheritance enabled");
        // Inside an exact folder: a child folder inherits one entry but is not protected; a
        // file inherits the one entry and is owner-only as a file.
        let parent = exact("parent");
        let child = parent.join("child");
        std::fs::create_dir(&child).unwrap();
        refused(&child, "unprotected child folder");
        let file = parent.join("file");
        std::fs::write(&file, b"x").unwrap();
        assert!(
            is_owner_only(&file).unwrap(),
            "inherited file: {}",
            shown(&file)
        );
    }

    /// Created objects carry the exact descriptor from the start; an existing one with an
    /// explicit grant for another account is made exact on its handle.
    #[test]
    fn create_and_make_exact_give_the_exact_descriptor() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("keys");
        let pinned = Pinned::create(&dir, Kind::Dir).unwrap();
        assert_eq!(pinned.verdict().unwrap(), Verdict::Exact);
        let file = Pinned::create(&dir.join("db"), Kind::File).unwrap();
        assert_eq!(file.verdict().unwrap(), Verdict::Exact);
        assert!(
            Pinned::create(&dir.join("db"), Kind::File).is_err(),
            "exists"
        );
        let other = root.path().join("other");
        std::fs::write(&other, b"x").unwrap();
        icacls(&other, &["/grant", "*S-1-1-0:R"]);
        let pinned_other = Pinned::open(&other, Kind::File).unwrap();
        assert_eq!(pinned_other.verdict().unwrap(), Verdict::Other);
        pinned_other.make_exact().unwrap();
        assert_eq!(pinned_other.verdict().unwrap(), Verdict::Exact);
        assert!(
            Pinned::open(&other, Kind::Dir).is_err(),
            "a file is not a folder"
        );
    }

    /// R1 P1-1: a pinned object cannot be renamed or deleted (so not swapped) while pinned.
    #[test]
    fn a_pinned_object_cannot_be_moved() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("keys");
        let folder_pin = Pinned::create(&dir, Kind::Dir).unwrap();
        let file = dir.join("db");
        let file_pin = Pinned::create(&file, Kind::File).unwrap();
        assert!(std::fs::rename(&file, dir.join("moved")).is_err());
        assert!(std::fs::remove_file(&file).is_err());
        drop(file_pin);
        assert!(std::fs::rename(&dir, root.path().join("moved")).is_err());
        let again = Pinned::open(&dir, Kind::Dir).unwrap();
        assert!(again.same_object(&folder_pin));
        drop((again, folder_pin));
        std::fs::rename(&file, dir.join("moved")).unwrap();
        std::fs::rename(&dir, root.path().join("moved")).unwrap();
    }

    #[test]
    fn a_junction_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let link = root.path().join("link");
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
        assert!(Pinned::open(&link, Kind::Dir).is_err());
        assert!(Pinned::open_readonly(&link, Kind::Dir).is_err());
        assert!(!is_owner_only(&link).unwrap());
    }
}
