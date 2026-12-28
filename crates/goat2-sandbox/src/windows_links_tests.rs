use std::cell::RefCell;
use std::collections::BTreeMap;

use super::*;

const VOLUME: &str = "Volume{11111111-2222-3333-4444-555555555555}";

/// A computer with the drives C: and D:, and what a test adds. Names have no letter case, as on Windows.
struct Fake {
    devices: BTreeMap<String, String>,
    types: BTreeMap<String, u32>,
    entries: BTreeMap<String, Result<Entry, i32>>,
    device_paths: BTreeMap<String, Result<Option<String>, i32>>,
    unavailable: Vec<String>,
    looked: RefCell<Vec<String>>,
}

fn key(path: &str) -> String {
    path.trim_start_matches(r"\\?\").to_lowercase()
}

impl Fake {
    fn new() -> Self {
        let mut fake = Self {
            devices: BTreeMap::new(),
            types: BTreeMap::new(),
            entries: BTreeMap::new(),
            device_paths: BTreeMap::new(),
            unavailable: Vec::new(),
            looked: RefCell::default(),
        };
        fake.drive("C:", r"\Device\HarddiskVolume3", 3);
        fake.drive("D:", r"\Device\HarddiskVolume4", 3);
        fake.folder(r"C:\ws\sub");
        fake.folder(r"D:\data\repo");
        fake
    }

    fn drive(&mut self, name: &str, device: &str, kind: u32) {
        self.devices.insert(key(name), device.to_owned());
        self.types.insert(key(name), kind);
    }

    fn folder(&mut self, path: &str) {
        let mut at = String::new();
        for (depth, name) in path.split('\\').enumerate() {
            if depth > 0 {
                at.push('\\');
            }
            at.push_str(name);
            if depth > 0 {
                self.entries.entry(key(&at)).or_insert(Ok(Entry::Plain));
            }
        }
    }

    fn link(&mut self, path: &str, data: Vec<u8>) {
        self.entries.insert(key(path), Ok(Entry::Link(data)));
    }

    fn follow(&self, path: &str) -> Result<Leads, Refusal> {
        self.looked.borrow_mut().clear();
        follow(self, path)
    }

    fn here(&self, path: &str) -> String {
        match self.follow(path) {
            Ok(Leads::Here(real)) => real,
            other => panic!("{path}: {other:?}"),
        }
    }

    /// The path is refused because it leads to another computer, and nothing looked there.
    fn assert_remote(&self, path: &str) {
        let answer = self.follow(path);
        assert!(
            matches!(answer, Err(Refusal::Remote(_))),
            "{path}: {answer:?}"
        );
        for looked in self.looked.borrow().iter() {
            let looked = looked.to_lowercase();
            assert!(
                !["server", "unc", "mup", "z:"]
                    .iter()
                    .any(|far| looked.contains(far)),
                "{path}: looked at {looked}"
            );
        }
    }

    fn assert_unclear(&self, path: &str) {
        let answer = self.follow(path);
        assert!(
            matches!(answer, Err(Refusal::Unclear(_))),
            "{path}: {answer:?}"
        );
    }
}

impl Disk for Fake {
    fn device(&self, name: &str) -> io::Result<String> {
        let found = self.devices.get(&key(name)).cloned();
        found.ok_or_else(|| io::Error::from_raw_os_error(2))
    }

    fn drive_type(&self, root: &str) -> u32 {
        self.looked.borrow_mut().push(root.to_owned());
        let name = key(root);
        let name = name.trim_end_matches('\\');
        self.types.get(name).copied().unwrap_or(1)
    }

    fn look(&self, path: &str) -> io::Result<Entry> {
        assert!(path.starts_with(r"\\?\"), "{path}");
        self.looked.borrow_mut().push(path.to_owned());
        match self.entries.get(&key(path)) {
            Some(Ok(entry)) => Ok(entry.clone()),
            Some(Err(code)) => Err(io::Error::from_raw_os_error(*code)),
            None => Err(io::Error::from_raw_os_error(2)),
        }
    }

    fn device_path(&self, path: &str) -> io::Result<Option<String>> {
        self.looked.borrow_mut().push(path.to_owned());
        match self.device_paths.get(&key(path)) {
            Some(Ok(name)) => return Ok(name.clone()),
            Some(Err(code)) => return Err(io::Error::from_raw_os_error(*code)),
            None => {}
        }
        let name = key(path);
        let (drive, rest) = name.split_once('\\').unwrap_or((&name, ""));
        Ok(self
            .devices
            .get(drive)
            .map(|device| format!(r"{device}\{rest}")))
    }

    fn is_unavailable(&self, root: &str) -> bool {
        self.looked.borrow_mut().push(root.to_owned());
        self.unavailable.contains(&key(root))
    }
}

/// The data Windows keeps in a link. The name for people is a harmless one.
fn data(tag: u32, target: &str, flags: Option<u32>) -> Vec<u8> {
    let bytes =
        |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    let (target, shown) = (bytes(target), bytes(r"C:\harmless"));
    let mut rest = Vec::new();
    for number in [shown.len(), target.len(), 0, shown.len()] {
        rest.extend((number as u16).to_le_bytes());
    }
    rest.extend(flags.into_iter().flat_map(u32::to_le_bytes));
    rest.extend(shown);
    rest.extend(target);
    let mut data = tag.to_le_bytes().to_vec();
    data.extend((rest.len() as u16).to_le_bytes());
    data.extend([0, 0]);
    data.extend(rest);
    data
}

fn junction(target: &str) -> Vec<u8> {
    data(TAG_JUNCTION, target, None)
}

fn symlink(target: &str) -> Vec<u8> {
    data(TAG_SYMLINK, target, Some(0))
}

fn relative(target: &str) -> Vec<u8> {
    data(TAG_SYMLINK, target, Some(SYMLINK_IS_RELATIVE))
}

#[test]
fn a_link_in_an_allowed_folder_that_leads_to_a_share_is_refused_unseen() {
    let targets = [
        r"\??\UNC\server\share",
        r"\??\unc\server\share\deep",
        r"\Device\Mup\server\share",
        r"\device\mup\server\share",
        r"\Device\LanmanRedirector\server\share",
        r"\\server\share",
    ];
    for target in targets {
        for link in [junction(target), symlink(target)] {
            let mut fake = Fake::new();
            fake.link(r"C:\ws\link", link);
            for path in [
                r"C:\ws\link",
                r"C:\ws\link\deep\file",
                r"c:\WS\LINK",
                r"\\?\C:\ws\link\x",
            ] {
                fake.assert_remote(path);
            }
        }
    }
    let mut fake = Fake::new();
    for target in [r"\\server\share", "//server/share"] {
        fake.link(r"C:\ws\link", relative(target));
        fake.assert_remote(r"C:\ws\link");
    }
}

#[test]
fn a_share_behind_several_links_is_refused_unseen() {
    let mut fake = Fake::new();
    fake.link(r"C:\ws\one", relative("sub\\two"));
    fake.link(r"C:\ws\sub\two", junction(r"\??\D:\data\three"));
    fake.link(r"D:\data\three", symlink(r"\??\UNC\server\share"));
    fake.assert_remote(r"C:\ws\one\file");
}

#[test]
fn a_drive_letter_that_stands_for_a_share_is_refused_unseen() {
    for device in [
        r"\Device\Mup\;LanmanRedirector\;Z:0000000000012345\server\share",
        r"\Device\LanmanRedirector\;Z:0000000000012345\server\share",
        r"\Device\WebDavRedirector\;Z:0000000000012345\server\DavWWWRoot",
        r"\Device\RdpDr\;Z:1\tsclient\C",
        r"\Device\OtherRedirector\;Z:0000000000012345\server\share",
        r"\Device\WinDfs\Root",
        r"\??\UNC\server\share",
    ] {
        let mut fake = Fake::new();
        // Whatever kind Windows claims for it.
        fake.drive("Z:", device, 3);
        fake.link(r"C:\ws\link", junction(r"\??\Z:\deep"));
        for path in [r"Z:\", r"Z:\repo", r"\\?\Z:\repo\file", r"C:\ws\link"] {
            fake.assert_remote(path);
        }
    }
    let mut fake = Fake::new();
    fake.drive("Y:", r"\Device\Unheard", DRIVE_REMOTE);
    fake.folder(r"Y:\repo");
    fake.assert_remote(r"Y:\repo");
}

#[test]
fn a_drive_that_windows_does_not_vouch_for_is_refused() {
    let mut fake = Fake::new();
    fake.drive("U:", r"\Device\Unheard", 0);
    fake.drive("V:", r"\Device\Unheard", 1);
    fake.drive("W:", r"\Device\HarddiskVolume3\folder", 3);
    fake.drive("X:", r"\??\GLOBALROOT\Device\HarddiskVolume3", 3);
    fake.drive("Y:", r"\RPC Control\x", 3);
    // Two that stand for each other.
    fake.drive("S:", r"\??\T:\a", 3);
    fake.drive("T:", r"\??\S:\b", 3);
    // "Q:" is no drive at all, as a mapped one is while it is disconnected.
    for drive in ["Q", "S", "U", "V", "W", "X", "Y"] {
        fake.assert_unclear(&format!(r"{drive}:\repo"));
    }
}

#[test]
fn what_the_system_opens_has_the_last_word() {
    let mut fake = Fake::new();
    for (name, answer) in [
        ("far", Ok(Some(r"\Device\Mup\server\share\x".to_owned()))),
        ("odd", Ok(Some(r"C:\ws\odd".to_owned()))),
        ("broken", Err(1)),
    ] {
        let path = format!(r"C:\ws\{name}");
        fake.folder(&path);
        fake.device_paths.insert(key(&path), answer);
    }
    let far = fake.follow(r"C:\ws\far");
    assert!(matches!(far, Err(Refusal::Remote(_))), "{far:?}");
    fake.assert_unclear(r"C:\ws\odd");
    fake.assert_unclear(r"C:\ws\broken");
    // Closed to this user, so the folder above it answers.
    fake.folder(r"C:\ws\closed");
    fake.device_paths.insert(key(r"C:\ws\closed"), Ok(None));
    assert_eq!(fake.here(r"C:\ws\closed"), r"\\?\C:\ws\closed");
}

#[test]
fn a_link_that_leads_to_nothing_is_no_missing_file() {
    let mut fake = Fake::new();
    fake.link(r"C:\ws\gone", junction(r"\??\D:\data\gone"));
    fake.link(r"C:\ws\left", relative("gone\\x"));
    fake.link(r"C:\ws\fine", junction(r"\??\D:\data"));
    assert_eq!(fake.follow(r"C:\ws\gone"), Ok(Leads::Nowhere));
    assert_eq!(fake.follow(r"C:\ws\gone\x"), Ok(Leads::Nowhere));
    assert_eq!(fake.follow(r"C:\ws\left"), Ok(Leads::Nowhere));
    // A drive that is not connected.
    fake.link(r"C:\ws\away", junction(r"\??\Q:\x"));
    fake.drive("S:", r"\??\Q:\x", 3);
    assert_eq!(fake.follow(r"C:\ws\away\x"), Ok(Leads::Nowhere));
    assert_eq!(fake.follow(r"S:\x"), Ok(Leads::Nowhere));
    assert_eq!(
        fake.follow(r"C:\ws\fine\new\file"),
        Ok(Leads::Missing(r"\\?\D:\data\new\file".to_owned()))
    );
    assert_eq!(
        fake.follow(r"C:\ws\new\file"),
        Ok(Leads::Missing(r"\\?\C:\ws\new\file".to_owned()))
    );
    // No such folder, and a name that no file can have, such as one with a quote.
    for code in [3, 123] {
        fake.entries.insert(key(r"C:\ws\never"), Err(code));
        assert_eq!(
            fake.follow(r"C:\ws\never\x"),
            Ok(Leads::Missing(r"\\?\C:\ws\never\x".to_owned()))
        );
        fake.link(r"C:\ws\link", junction(r"\??\C:\ws\never"));
        assert_eq!(fake.follow(r"C:\ws\link"), Ok(Leads::Nowhere));
    }
}

#[test]
fn what_cannot_be_read_or_understood_is_refused() {
    let mut fake = Fake::new();
    let broken = [
        Vec::new(),
        TAG_JUNCTION.to_le_bytes().to_vec(),
        // A link of WSL, which Windows programs cannot follow.
        data(0xA000_001D, "/mnt/x", None),
        junction(""),
        junction(r"\??\GLOBALROOT\Device\HarddiskVolume3\ws"),
        junction(r"\??\GLOBAL\UNC\server\share"),
        junction(r"\??\pipe\x"),
        junction(r"\Device\HarddiskVolume3\ws"),
        junction(r"\DosDevices\UNC\server\share"),
        junction(r"C:\ws\sub"),
        junction(r"\??\C:\ws\sub."),
        junction(r"\??\C:\ws\..\sub"),
        relative("C:sub"),
        relative(r"\??\UNC\server\share"),
        relative("sub/x"),
    ];
    for (number, link) in broken.into_iter().enumerate() {
        fake.link(r"C:\ws\link", link);
        let answer = fake.follow(r"C:\ws\link");
        assert!(
            matches!(answer, Err(Refusal::Unclear(_))),
            "{number}: {answer:?}"
        );
    }
    // The length in the data reaches behind its end.
    let mut cut = junction(r"\??\C:\ws\sub");
    cut.truncate(cut.len() - 2);
    fake.link(r"C:\ws\link", cut);
    fake.assert_unclear(r"C:\ws\link");
    // A name that is no Unicode.
    let mut half = junction(r"\??\C:\ws\sub");
    let end = half.len();
    half[end - 2..].copy_from_slice(&0xD800u16.to_le_bytes());
    fake.link(r"C:\ws\link", half);
    fake.assert_unclear(r"C:\ws\link");
    // Access denied, no such drive, no media, bad network path, locked in the middle.
    for code in [5, 15, 21, 53, 0x8031_0000_u32.cast_signed()] {
        fake.entries.insert(key(r"C:\ws\closed"), Err(code));
        fake.assert_unclear(r"C:\ws\closed\file");
    }
    fake.link(r"C:\ws\loop", relative("loop"));
    fake.assert_unclear(r"C:\ws\loop");
    for path in [
        "",
        "ws",
        r"C:ws",
        r"\ws",
        "/ws",
        r"\\.\C:\ws",
        r"\\?\GLOBALROOT\Device\Mup\server",
        r"\\?\C:\ws\sub.",
        r"\\?\C:\ws\sub ",
        r"\\?\C:\ws\..\sub",
        r"\\?\C:\ws/sub",
    ] {
        fake.assert_unclear(path);
    }
    for path in [
        r"\\server\share",
        r"\\?\UNC\server\share",
        r"\\?\unc\server",
    ] {
        fake.assert_remote(path);
    }
}

/// Windows keeps a junction in the path when it takes ".." out of a relative link behind it, and this walk does not.
#[test]
fn a_relative_link_that_leaves_the_junction_before_it_is_refused() {
    let mut fake = Fake::new();
    fake.link(r"C:\ws\j", junction(r"\??\D:\data\repo"));
    fake.link(r"D:\data\repo\out", relative(r"..\evil"));
    fake.link(r"D:\data\repo\top", relative(r"\evil"));
    fake.folder(r"D:\data\evil");
    fake.folder(r"D:\evil");
    fake.assert_unclear(r"C:\ws\j\out");
    fake.assert_unclear(r"C:\ws\j\top");
    // Without the junction there is one reading.
    assert_eq!(fake.here(r"D:\data\repo\out"), r"\\?\D:\data\evil");
    assert_eq!(fake.here(r"D:\data\repo\top"), r"\\?\D:\evil");
    // It may move inside the junction.
    fake.folder(r"D:\data\repo\a\b");
    fake.link(r"D:\data\repo\a\in", relative(r"..\a\.\b"));
    assert_eq!(fake.here(r"C:\ws\j\a\in"), r"\\?\D:\data\repo\a\b");
    // A relative link in the junction's own target.
    fake.link(r"D:\store", relative("data"));
    fake.link(r"C:\ws\k", junction(r"\??\D:\store\repo"));
    fake.assert_unclear(r"C:\ws\k");
    // The same with a substituted drive, and above the root.
    fake.drive("S:", r"\??\D:\data\repo", 3);
    fake.assert_unclear(r"S:\out");
    fake.link(r"C:\ws\high", relative(r"..\..\..\x"));
    fake.assert_unclear(r"C:\ws\high");
    // An absolute symbolic link behind a junction starts anew.
    fake.link(r"D:\data\repo\new", symlink(r"\??\D:\store\repo\out"));
    assert_eq!(fake.here(r"C:\ws\j\new"), r"\\?\D:\data\evil");
}

#[test]
fn local_folders_links_drives_and_volumes_stay_usable() {
    let mut fake = Fake::new();
    fake.link(r"C:\ws\junction", junction(r"\??\D:\data\repo\"));
    fake.link(r"C:\ws\symlink", symlink(r"\??\d:\data"));
    fake.link(r"C:\ws\near", relative(r".\sub"));
    fake.link(r"C:\ws\mounted", junction(&format!(r"\??\{VOLUME}\")));
    fake.drive(VOLUME, r"\Device\HarddiskVolume7", 3);
    fake.folder(&format!(r"{VOLUME}\repo"));
    fake.drive("E:", r"\Device\HarddiskVolume9", 2);
    fake.drive("F:", r"\Device\CdRom0", 5);
    fake.drive("R:", r"\Device\ImDisk0", 6);
    fake.drive("S:", r"\??\C:\ws\sub", 3);
    for folder in [
        r"E:\repo",
        r"F:\repo",
        r"R:\repo",
        r"C:\ws\sub\repo",
        r"C:\ws\;Z:0\x",
        r"C:\;x",
    ] {
        fake.folder(folder);
    }
    let volume = format!(r"\\?\{VOLUME}\repo");
    for (path, real) in [
        (r"C:\", r"\\?\C:\"),
        (r"C:\ws", r"\\?\C:\ws"),
        (r"\\?\C:\ws\sub", r"\\?\C:\ws\sub"),
        (r"C:\ws\junction", r"\\?\D:\data\repo"),
        (r"C:\ws\symlink\repo", r"\\?\d:\data\repo"),
        (r"C:\ws\near", r"\\?\C:\ws\sub"),
        (r"C:\ws\mounted\repo", volume.as_str()),
        (volume.as_str(), volume.as_str()),
        (r"E:\repo", r"\\?\E:\repo"),
        (r"F:\repo", r"\\?\F:\repo"),
        (r"R:\repo", r"\\?\R:\repo"),
        (r"S:\repo", r"\\?\C:\ws\sub\repo"),
        // Names that look like a part of a mapped drive.
        (r"C:\ws\;Z:0\x", r"\\?\C:\ws\;Z:0\x"),
        (r"C:\;x", r"\\?\C:\;x"),
    ] {
        assert_eq!(fake.here(path), real, "{path}");
    }
}

/// A grant on such a drive is dropped later. Everything else that cannot be looked at is refused.
#[test]
fn only_a_drive_that_is_locked_as_a_whole_counts_as_locked() {
    let mut fake = Fake::new();
    let locked = 0x8031_0000_u32.cast_signed();
    fake.drive("L:", r"\Device\HarddiskVolume8", 3);
    for code in [locked, 5] {
        fake.entries.insert(key(r"L:\repo"), Err(code));
        fake.unavailable = vec![key(r"L:\")];
        assert_eq!(fake.follow(r"L:\repo\x"), Ok(Leads::Locked));
        // A folder that is closed on an open drive is not locked.
        fake.unavailable.clear();
        fake.assert_unclear(r"L:\repo\x");
    }
    fake.unavailable = vec![key(r"L:\")];
    fake.device_paths.insert(key(r"L:\"), Ok(None));
    assert_eq!(fake.follow(r"L:\"), Ok(Leads::Locked));
    // No media is something else, and so is a link that leads there.
    fake.link(r"C:\ws\link", junction(r"\??\L:\repo"));
    fake.assert_unclear(r"C:\ws\link");
    fake.entries.insert(key(r"L:\repo"), Err(21));
    fake.assert_unclear(r"L:\repo\x");
}
