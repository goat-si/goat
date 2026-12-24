//! Tests of [super] (owner_acl), kept beside it so the module stays small.

use super::*;

fn icacls(path: &Path, args: &[&str]) {
    let out = std::process::Command::new("icacls")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "icacls {args:?} failed");
}

/// Replace the whole DACL on `path` with the protected DACL of `sddl_text` (e.g. `D:P(...)`).
/// icacls cannot: `/inheritance:r` drops only inherited entries and `/grant:r` replaces only the
/// named SID's, so the explicit SYSTEM and Administrators entries an elevated token's
/// `create_dir` writes would survive.
fn set_protected_dacl(path: &Path, sddl_text: &str) {
    use windows_sys::Win32::Security::Authorization::SetNamedSecurityInfoW;
    let sd = sddl(sddl_text).unwrap();
    let (mut present, mut defaulted) = (0, 0);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: sd is a valid descriptor (alive here); dacl points into it.
    let ok = unsafe { GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted) };
    assert!(
        ok != 0 && present != 0 && !dacl.is_null(),
        "no DACL in {sddl_text}"
    );
    let wide = wide(path);
    // SAFETY: wide is NUL-terminated; dacl is a valid ACL inside sd, which outlives the call.
    let err = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            std::ptr::null(),
        )
    };
    assert_eq!(err, ERROR_SUCCESS, "SetNamedSecurityInfoW({sddl_text})");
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

/// SE_TAKE_OWNERSHIP_PRIVILEGE and SE_RESTORE_PRIVILEGE (wdm.h), the well-known privilege LUIDs.
const TAKE_OWNERSHIP_PRIVILEGE: u32 = 9;
const RESTORE_PRIVILEGE: u32 = 18;
/// GENERIC_ALL (winnt.h): maps to every right on a file, WRITE_OWNER included.
const GENERIC_ALL: u32 = 0x1000_0000;

/// True when this process's token holds the well-known privilege `luid` enabled.
fn privilege_enabled(luid: u32) -> bool {
    use windows_sys::Win32::Security::{
        GetTokenInformation, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_PRIVILEGES,
        TOKEN_QUERY, TokenPrivileges,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle of the current process needs no closing; token is closed below.
    assert_ne!(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) },
        0
    );
    let mut len = 0u32;
    // SAFETY: a size query with no buffer; it fails with ERROR_INSUFFICIENT_BUFFER and sets len.
    unsafe { GetTokenInformation(token, TokenPrivileges, std::ptr::null_mut(), 0, &mut len) };
    let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: buf holds at least len bytes.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenPrivileges,
            buf.as_mut_ptr().cast(),
            len,
            &mut len,
        )
    };
    // SAFETY: token came from OpenProcessToken above.
    unsafe { CloseHandle(token) };
    assert_ne!(ok, 0, "GetTokenInformation(TokenPrivileges)");
    let privileges = buf.as_ptr().cast::<TOKEN_PRIVILEGES>();
    // SAFETY: buf holds the TOKEN_PRIVILEGES GetTokenInformation wrote: PrivilegeCount entries
    // from its Privileges array on, all inside buf (8-byte aligned).
    let entries: &[LUID_AND_ATTRIBUTES] = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!((*privileges).Privileges).cast(),
            (*privileges).PrivilegeCount as usize,
        )
    };
    entries.iter().any(|entry| {
        entry.Luid.LowPart == luid
            && entry.Luid.HighPart == 0
            && entry.Attributes & SE_PRIVILEGE_ENABLED != 0
    })
}

/// The DACL entries on `pinned`, read on its handle: (ACE type, SID as text, access mask).
fn dacl_entries(pinned: &Pinned) -> Vec<(u8, String, u32)> {
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: the handle is open with READ_CONTROL; dacl points into sd, which LocalSd frees.
    let err = unsafe {
        GetSecurityInfo(
            pinned.handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    assert_eq!(err, ERROR_SUCCESS, "GetSecurityInfo(DACL)");
    let _sd = LocalSd(sd);
    assert!(!dacl.is_null(), "no DACL");
    // SAFETY: dacl is a valid ACL inside sd (alive here).
    let count = unsafe { (*dacl).AceCount };
    (0..u32::from(count))
        .map(|index| {
            let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
            // SAFETY: index < AceCount; GetAce points ace into the ACL.
            assert_ne!(unsafe { GetAce(dacl, index, &mut ace) }, 0, "GetAce");
            // SAFETY: every ACE starts with an ACE_HEADER.
            let kind = unsafe { (*ace.cast::<ACE_HEADER>()).AceType };
            if kind != ACCESS_ALLOWED {
                return (kind, String::new(), 0);
            }
            let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
            // SAFETY: an ACCESS_ALLOWED ACE is an ACCESS_ALLOWED_ACE whose SID starts at SidStart.
            let (sid, mask): (PSID, u32) =
                unsafe { ((&raw mut (*allowed).SidStart).cast(), (*allowed).Mask) };
            (kind, sid_text(sid).unwrap(), mask)
        })
        .collect()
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

/// A folder this user owns but may not take ownership of (no entry grants it WRITE_OWNER: a
/// sandbox account's temp folder, Modify only), with another account that may change it, is
/// still made exact through the owner's implied right to set the DACL.
///
/// The DACL-only pin and `make_exact` on it are proven on every token. Whether `Pinned::open`
/// takes that fallback depends on the token: an enabled SeTakeOwnershipPrivilege, or an enabled
/// SeRestorePrivilege with the backup-semantics open, grants WRITE_OWNER past the DACL (an
/// elevated CI runner); without either the full open must be refused and the fallback taken.
#[test]
fn an_owned_folder_without_write_owner_is_made_exact() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("modify-only");
    std::fs::create_dir(&dir).unwrap();
    let sid = user_sid();
    // This user owns the folder: an elevated token's default owner is Administrators, so hand it
    // over there (the inherited Full control allows it); where this user already owns it, leave
    // it, since setting even the same owner needs WRITE_OWNER.
    if !Pinned::open_readonly(&dir, Kind::Dir)
        .unwrap()
        .owned_by_this_user()
        .unwrap()
    {
        icacls(&dir, &["/setowner", &format!("*{sid}")]);
    }
    // Exactly two Modify grants (icacls' M: FILE_GENERIC_READ | FILE_GENERIC_WRITE |
    // FILE_GENERIC_EXECUTE | DELETE), protected, replacing every entry `create_dir` wrote.
    set_protected_dacl(
        &dir,
        &format!("D:P(A;OICI;0x1301bf;;;{sid})(A;OICI;0x1301bf;;;WD)"),
    );
    // Fixture: exactly the two Modify grants, so no entry grants WRITE_OWNER and only a privilege
    // can (GENERIC_ALL would map to it).
    let entries = dacl_entries(&Pinned::open_readonly(&dir, Kind::Dir).unwrap());
    let mut sids: Vec<&str> = entries.iter().map(|(_, sid, _)| sid.as_str()).collect();
    sids.sort_unstable();
    let mut expected = vec![sid.as_str(), "S-1-1-0"];
    expected.sort_unstable();
    assert_eq!(sids, expected, "{}", shown(&dir));
    for (kind, who, mask) in &entries {
        assert_eq!(*kind, ACCESS_ALLOWED, "{who}: {}", shown(&dir));
        assert_eq!(
            mask & (WRITE_OWNER | GENERIC_ALL),
            0,
            "{who}: {}",
            shown(&dir)
        );
    }
    let privileged =
        privilege_enabled(TAKE_OWNERSHIP_PRIVILEGE) || privilege_enabled(RESTORE_PRIVILEGE);
    let opened = Pinned::open(&dir, Kind::Dir).unwrap();
    match Pinned::open_with(&dir, Kind::Dir, PIN_ACCESS) {
        Ok(_) => {
            assert!(
                privileged,
                "WRITE_OWNER granted with no entry and no enabled privilege: {}",
                shown(&dir)
            );
            assert!(opened.owner_settable);
        }
        Err(full) => {
            assert!(!privileged, "{full}: {}", shown(&dir));
            assert_eq!(
                full.raw_os_error(),
                Some(ERROR_ACCESS_DENIED as i32),
                "{}",
                shown(&dir)
            );
            // So the pin came from the owner's implied right to set the DACL.
            assert!(!opened.owner_settable);
        }
    }
    drop(opened);
    let pinned = Pinned::open_dacl_only(&dir, Kind::Dir).unwrap();
    assert!(!pinned.owner_settable);
    assert!(pinned.owned_by_this_user().unwrap(), "{}", shown(&dir));
    assert_eq!(pinned.verdict().unwrap(), Verdict::Other, "{}", shown(&dir));
    pinned.make_exact().unwrap();
    assert_eq!(pinned.verdict().unwrap(), Verdict::Exact, "{}", shown(&dir));
    drop(pinned);
    assert!(is_owner_only(&dir).unwrap(), "{}", shown(&dir));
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

fn strict_departure(text: &str) -> Option<&'static str> {
    let sd = sddl(text).unwrap();
    let user = TokenUser::current().unwrap();
    owner_only_departure(sd.0, user.sid()).unwrap()
}

fn described(text: &str, kind: Kind) -> String {
    let sd = sddl(text).unwrap();
    let user = TokenUser::current().unwrap();
    describe(sd.0, user.sid(), kind).unwrap()
}

/// #7004: the shapes of a file that names this user alone, though [Verdict] knows only two.
#[test]
fn the_strict_rule_accepts_every_shape_that_names_only_this_user() {
    let me = user_sid();
    for (dacl, why) in [
        (format!("D:P(A;;FA;;;{me})"), "exact"),
        (format!("D:(A;ID;FA;;;{me})"), "inherited"),
        (format!("D:P(A;ID;FA;;;{me})"), "inherited but protected"),
        (format!("D:(A;;FA;;;{me})"), "explicit, not protected"),
        (format!("D:(A;;FA;;;{me})(A;ID;FA;;;{me})"), "two entries"),
        (format!("D:P(A;;FA;;;{me})(A;;FR;;;{me})"), "full and read"),
        (format!("D:P(A;;GA;;;{me})"), "generic full control"),
        (format!("D:P(A;OICI;FA;;;{me})"), "OI|CI on a file"),
    ] {
        let text = format!("O:{me}{dacl}");
        assert_eq!(strict_departure(&text), None, "{why}: {text}");
    }
}

/// Everything else is refused, and the log line names the reason and the account.
#[test]
fn the_strict_rule_refuses_and_describes_each_departure() {
    let me = user_sid();
    let mine = format!("(A;;FA;;;{me})");
    for (text, reason, shows) in [
        (format!("O:WDD:P{mine}"), "owner_mismatch", "owner=S-1-1-0"),
        (
            format!("O:BAD:{mine}"),
            "owner_mismatch",
            "owner=S-1-5-32-544",
        ),
        (format!("D:P{mine}"), "no_owner", "owner=none"),
        (format!("O:{me}"), "no_dacl", "dacl=missing"),
        (
            format!("O:{me}D:NO_ACCESS_CONTROL"),
            "no_dacl",
            "dacl=missing",
        ),
        (format!("O:{me}D:P"), "empty_dacl", "ace_count=0"),
        (
            format!("O:{me}D:{mine}(A;;FR;;;WD)"),
            "foreign_account",
            "sid=S-1-1-0)",
        ),
        (
            format!("O:{me}D:{mine}(A;;FR;;;BU)"),
            "foreign_account",
            "sid=S-1-5-32-545)",
        ),
        (
            format!("O:{me}D:{mine}(A;ID;FA;;;SY)"),
            "foreign_account",
            "sid=S-1-5-18)",
        ),
        (
            format!("O:{me}D:{mine}(A;ID;FA;;;BA)"),
            "foreign_account",
            "sid=S-1-5-32-544)",
        ),
        (
            format!("O:{me}D:(D;;FW;;;BG){mine}"),
            "deny_entry",
            "type=1 ",
        ),
        (
            format!("O:{me}D:{mine}(OA;;FA;bf967aba-0de6-11d0-a285-00aa003049e2;;{me})"),
            "unknown_entry",
            "sid=unread)",
        ),
        (
            format!("O:{me}D:{mine}(A;OICIIO;FA;;;{me})"),
            "entry_flags",
            "flags=0x0b",
        ),
        (
            format!("O:{me}D:{mine}(A;OINP;FA;;;{me})"),
            "entry_flags",
            "flags=0x05",
        ),
        (
            format!("O:{me}D:{mine}(A;;GR;;;{me})"),
            "entry_mask",
            "mask=0x80000000",
        ),
        (
            format!("O:{me}D:P(A;;FR;;;{me})"),
            "partial_access",
            "mask=0x00120089",
        ),
        (
            format!("O:{me}D:P(A;;FR;;;{me})(A;;FW;;;{me})"),
            "partial_access",
            "ace_count=2",
        ),
    ] {
        assert_eq!(strict_departure(&text), Some(reason), "{text}");
        let line = described(&text, Kind::File);
        assert!(line.starts_with(&format!("reason={reason} ")), "{line}");
        assert!(line.contains(shows), "missing {shows:?}: {line}");
        assert!(line.contains(&format!("expected_user={me} ")), "{line}");
    }
}

#[test]
fn a_description_is_bounded_and_says_when_nothing_departs() {
    let me = user_sid();
    let exact = described(&format!("O:{me}D:P(A;;FA;;;{me})"), Kind::File);
    assert!(exact.starts_with("reason=none "), "{exact}");
    assert!(exact.contains("protected=true"), "{exact}");
    let folder = described(&format!("O:{me}D:(A;OICI;FA;;;{me})"), Kind::Dir);
    assert!(folder.starts_with("reason=not_exact "), "{folder}");
    let many = format!("O:{me}D:P{}", format!("(A;;FA;;;{me})").repeat(11));
    let many = described(&many, Kind::File);
    assert!(many.contains("ace_count=11"), "{many}");
    assert!(
        many.contains(" ace7=(") && !many.contains(" ace8=("),
        "{many}"
    );
    assert!(many.ends_with(" more_aces=3"), "{many}");
}

/// The rule read on a real file's handle, then made exact; a folder never qualifies.
#[test]
fn a_file_with_two_entries_for_this_user_is_made_exact() {
    let root = tempfile::tempdir().unwrap();
    let me = user_sid();
    let file = root.path().join("side");
    drop(Pinned::create(&file, Kind::File).unwrap());
    set_protected_dacl(&file, &format!("D:P(A;;FA;;;{me})(A;;FR;;;{me})"));
    let pinned = Pinned::open(&file, Kind::File).unwrap();
    assert_eq!(
        pinned.verdict().unwrap(),
        Verdict::Other,
        "{}",
        shown(&file)
    );
    assert!(pinned.is_strictly_owner_only_file().unwrap());
    assert!(pinned.is_owner_only_file_of_user_or_admins().unwrap());
    pinned.make_exact().unwrap();
    assert_eq!(
        pinned.verdict().unwrap(),
        Verdict::Exact,
        "{}",
        shown(&file)
    );
    drop(pinned);
    set_protected_dacl(&file, &format!("D:P(A;;FA;;;{me})(A;;FR;;;WD)"));
    let pinned = Pinned::open(&file, Kind::File).unwrap();
    assert!(!pinned.is_strictly_owner_only_file().unwrap());
    assert!(!pinned.is_owner_only_file_of_user_or_admins().unwrap());
    let line = pinned.describe_acl().unwrap();
    assert!(line.starts_with("reason=foreign_account "), "{line}");
    let dir = Pinned::create(&root.path().join("dir"), Kind::Dir).unwrap();
    assert!(!dir.is_strictly_owner_only_file().unwrap());
    assert!(!dir.is_owner_only_file_of_user_or_admins().unwrap());
}

/// #7004: what an elevated GOAT's SQLite leaves in the private folder is owned by Administrators and
/// names this user alone. Any other owner, and any entry for another account (Administrators and
/// SYSTEM included), is still refused.
#[test]
fn a_file_of_an_elevated_process_that_names_only_this_user_is_owner_only() {
    let me = user_sid();
    let only_user = |text: &str| {
        let sd = sddl(text).unwrap();
        let user = TokenUser::current().unwrap();
        names_only_user(sd.0, user.sid()).unwrap()
    };
    for owner in [me.as_str(), "BA"] {
        for dacl in [
            format!("D:(A;ID;FA;;;{me})"),
            format!("D:AI(A;ID;FA;;;{me})"),
            format!("D:P(A;;FA;;;{me})"),
        ] {
            assert!(only_user(&format!("O:{owner}{dacl}")), "O:{owner}{dacl}");
        }
        for dacl in [
            format!("D:(A;ID;FA;;;{me})(A;ID;FR;;;BU)"),
            format!("D:(A;ID;FA;;;{me})(A;ID;FR;;;WD)"),
            format!("D:(A;ID;FA;;;{me})(A;ID;FR;;;AU)"),
            format!("D:(A;ID;FA;;;{me})(A;ID;FA;;;BA)"),
            format!("D:(A;ID;FA;;;{me})(A;ID;FA;;;SY)"),
            format!("D:(D;ID;FW;;;BG)(A;ID;FA;;;{me})"),
            "D:(A;ID;FA;;;BA)".to_owned(),
            "D:P".to_owned(),
            "D:NO_ACCESS_CONTROL".to_owned(),
            String::new(),
        ] {
            assert!(!only_user(&format!("O:{owner}{dacl}")), "O:{owner}{dacl}");
        }
    }
    for owner in ["O:WD", "O:BU", "O:SY", "O:AU", ""] {
        let text = format!("{owner}D:(A;ID;FA;;;{me})");
        assert!(!only_user(&text), "{text}");
    }
}

/// The change number rises with every change of the object, a repaired permission included, and a
/// folder shows in its times that something in it was removed.
#[test]
fn a_change_shows_in_the_change_number_or_the_times() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dir");
    drop(Pinned::create(&dir, Kind::Dir).unwrap());
    let (file, other) = (dir.join("file"), dir.join("other"));
    drop(Pinned::create(&other, Kind::File).unwrap());
    drop(Pinned::create(&file, Kind::File).unwrap());
    let pin = |path: &Path, kind| Pinned::open_readonly(path, kind).unwrap();
    let number = |path: &Path, kind| pin(path, kind).change_number().unwrap();
    let Some(made) = number(&file, Kind::File) else {
        eprintln!("NOT RUN: this volume keeps no change journal");
        return;
    };
    let (created, changed) = pin(&file, Kind::File).times().unwrap();
    assert_eq!(
        created, changed,
        "a new file is unchanged since it was made"
    );
    assert_eq!(
        number(&file, Kind::File),
        Some(made),
        "reading is no change"
    );
    icacls(&file, &["/grant", "*S-1-1-0:R"]);
    let exposed = number(&file, Kind::File).unwrap();
    assert!(exposed > made);
    icacls(&file, &["/remove:g", "*S-1-1-0"]);
    assert!(number(&file, Kind::File).unwrap() > exposed);
    assert!(number(&other, Kind::File).unwrap() < made, "not changed");
    let before = pin(&dir, Kind::Dir).times().unwrap().1;
    std::fs::remove_file(&other).unwrap();
    assert!(pin(&dir, Kind::Dir).times().unwrap().1 > before);
}

/// A file another program holds is told apart from a path that holds something else.
#[test]
fn a_held_file_and_a_wrong_object_are_told_apart() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("held");
    std::fs::write(&file, b"x").unwrap();
    // Read and write: Windows may share an exclusive open that only reads with other readers
    // (IoSetShareAccessEx), and then nothing is held.
    let held = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(&file)
        .unwrap();
    // Control: a plain open, without the pin's backup semantics, is refused too.
    let plain = std::fs::File::open(&file).expect_err("the fixture does not hold the file");
    assert!(is_transient_lock(&plain), "{plain}");
    let err = Pinned::open_readonly(&file, Kind::File)
        .expect_err("the pin opened a file that a plain open could not");
    assert!(is_transient_lock(&err) && !WrongObject::is(&err), "{err}");
    drop(held);
    Pinned::open_readonly(&file, Kind::File).unwrap();
    let err = Pinned::open_readonly(&file, Kind::Dir).unwrap_err();
    assert!(WrongObject::is(&err) && !is_transient_lock(&err), "{err}");
    let lock = std::io::Error::from_raw_os_error(ERROR_LOCK_VIOLATION as i32);
    assert!(is_transient_lock(&lock));
    let denied = std::io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32);
    assert!(!is_transient_lock(&denied) && !WrongObject::is(&denied));
}
