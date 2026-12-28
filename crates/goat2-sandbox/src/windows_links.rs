//! Where a path on a Windows computer really leads, found out without contacting another computer.
//!
//! The first look at a network share signs in to its server with the user's NTLM credentials. So nothing here opens a
//! path as a whole, which would follow every link in it. The walk looks at one name at a time, does not follow it, and
//! reads where a link leads as text. What leads to another computer is refused before anything looks there, and so is
//! everything that cannot be read or understood.
//!
//! The walk asks a [Disk], so its decisions are the same on every system and are tested on all of them. The real one is
//! in "windows_links/system.rs".

use std::collections::VecDeque;
use std::io;

#[cfg(windows)]
#[path = "windows_links/system.rs"]
mod system;
#[cfg(windows)]
pub(crate) use system::{PROGRAM, leads, link_target, refusal, resolve, resolve_whole};

/// As many links as Windows follows in one path is 63. The other walks of this crate stop at 40.
const MAX_LINKS: usize = 40;

const TAG_JUNCTION: u32 = 0xA000_0003;
const TAG_SYMLINK: u32 = 0xA000_000C;
const SYMLINK_IS_RELATIVE: u32 = 1;

/// What GetDriveTypeW answers for a drive of another computer.
const DRIVE_REMOTE: u32 = 4;
/// Removable, fixed, CD and RAM disks.
const LOCAL_DRIVES: [u32; 4] = [2, 3, 5, 6];
/// What Windows answers when nothing is under a name in a folder that was looked at: no such file, no such folder, and a
/// name that no file can have. Not Rust's "NotFound", which holds errors of the network and of drives as well.
const NOTHING_THERE: [u32; 3] = [2, 3, 123];
/// The same for the name of a drive: no such file.
const NO_SUCH_DEVICE: i32 = 2;

/// Devices that stand for other computers.
const NETWORK_DEVICES: [&str; 8] = [
    "Mup",
    "LanmanRedirector",
    "WebDavRedirector",
    "NfsRdr",
    "RdpDr",
    "WinDfs",
    "DfsClient",
    "vmsmb",
];

const LINK_TO_SHARE: &str = "a link in the path leads to a network share";
const NETWORK_DRIVE: &str = "a drive that stands for a network share is forbidden";
const LEADS_AWAY: &str = "the path leads to a network share";
const DRIVE_UNKNOWN: &str = "Windows does not say that this drive belongs to this computer";
const LINK_UNREADABLE: &str = "a link in the path cannot be read or leads to no plain folder";
const LINK_AMBIGUOUS: &str =
    "a relative link leads out of the junction, substituted drive or volume it is in";
const TOO_MANY_LINKS: &str = "the path has too many links";
const NAME_UNCLEAR: &str = "a name in the path means different files to different programs";
const UNREADABLE: &str =
    "the path cannot be looked at, so nothing shows that it stays on this computer";
const NO_DRIVE_PATH: &str = "the path does not start at a drive of this computer";

/// Why a path is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// It leads to another computer.
    Remote(&'static str),
    /// Nobody can tell.
    Unclear(&'static str),
}

/// Where a path of this computer leads. The paths have no links in them and start with "\\?\".
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Leads {
    Here(String),
    /// To a place where nothing is yet, in a folder that a program could make.
    Missing(String),
    /// A link leads to a place where nothing is.
    Nowhere,
    /// To a drive of this computer that is locked. Nothing on it can be reached.
    Locked,
}

/// What is under one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Entry {
    /// A file or folder, also one with a reparse point that is no link, such as a file of OneDrive.
    Plain,
    /// A reparse point that stands for another name, with its data.
    Link(Vec<u8>),
}

/// What the walk asks the system. No call may follow a link in the last name of its path. Those before it were looked
/// at already.
pub(crate) trait Disk {
    /// What the name of a drive ("C:") or volume ("Volume{...}") stands for, such as "\Device\HarddiskVolume3".
    fn device(&self, name: &str) -> io::Result<String>;
    /// What GetDriveTypeW answers for a root.
    fn drive_type(&self, root: &str) -> u32;
    fn look(&self, path: &str) -> io::Result<Entry>;
    /// The name the system has for what is open at "path", such as "\Device\HarddiskVolume3\work". None when it cannot be
    /// opened.
    fn device_path(&self, path: &str) -> io::Result<Option<String>>;
    /// Whether the root of a drive is locked or closed to this user.
    fn is_unavailable(&self, root: &str) -> bool;
}

/// Where a link leads, as its reparse data says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// From a drive or volume on. With a junction, Windows keeps the path it came by for relative links behind it.
    Absolute { path: Place, junction: bool },
    /// From the folder of the link on, or from the root when it starts with a backslash.
    Relative(String),
}

/// A drive or volume, and the names from its root on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    volume: String,
    names: Vec<String>,
}

impl Place {
    /// Read what follows the prefix "\\?\" or "\??\".
    fn read(text: &str) -> Result<Self, Refusal> {
        let (first, rest) = text.split_once('\\').unwrap_or((text, ""));
        if first.eq_ignore_ascii_case("UNC") {
            return Err(Refusal::Remote(LEADS_AWAY));
        }
        let bytes = first.as_bytes();
        let is_drive = bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        let is_volume = bytes
            .get(..7)
            .is_some_and(|start| start.eq_ignore_ascii_case(b"Volume{"))
            && first.ends_with('}');
        if !is_drive && !is_volume {
            return Err(Refusal::Unclear(NO_DRIVE_PATH));
        }
        let names: Vec<String> = rest
            .split('\\')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        if names.iter().all(|name| is_clear(name)) {
            Ok(Self {
                volume: first.to_owned(),
                names,
            })
        } else {
            Err(Refusal::Unclear(NAME_UNCLEAR))
        }
    }

    pub(crate) fn text(&self) -> String {
        format!(r"\\?\{}\", self.volume) + &self.names.join(r"\")
    }

    /// The root as GetDriveTypeW wants it.
    fn plain_root(&self) -> String {
        let prefix = if self.volume.len() == 2 { "" } else { r"\\?\" };
        format!(r"{prefix}{}\", self.volume)
    }
}

/// Whether every program reads this name in the same way. Behind "\\?\" Windows takes it as it is, elsewhere it drops
/// dots and blanks at the end.
fn is_clear(name: &str) -> bool {
    !name.ends_with(['.', ' ']) && !name.contains(['/', '\0'])
}

fn is_network_device(path: &str) -> bool {
    let device = strip_device(path).and_then(|rest| rest.split('\\').next());
    device.is_some_and(|device| {
        NETWORK_DEVICES
            .iter()
            .any(|known| known.eq_ignore_ascii_case(device))
    })
}

/// Whether a drive with this target is one of a redirector, also of one that is not known here. Its target is
/// "\Device\<redirector>\;Z:<session>\server\share".
fn is_mapped(target: &str) -> bool {
    let second = strip_device(target).and_then(|rest| rest.split('\\').nth(1));
    is_network_device(target) || second.is_some_and(|name| name.starts_with(';'))
}

fn strip_device(path: &str) -> Option<&str> {
    let start = path.get(..8)?;
    start.eq_ignore_ascii_case(r"\Device\").then(|| &path[8..])
}

/// Read the data of a reparse point that stands for another name. The name for programs in it is taken, and the one for
/// people, which can say something else, is not.
pub(crate) fn read_link(data: &[u8]) -> Result<Target, Refusal> {
    let unreadable = Refusal::Unclear(LINK_UNREADABLE);
    let short = |at: usize| -> Result<usize, Refusal> {
        let bytes = data.get(at..at + 2).ok_or(unreadable)?;
        Ok(usize::from(u16::from_le_bytes([bytes[0], bytes[1]])))
    };
    let long = |at: usize| Ok(short(at)? as u32 | (short(at + 2)? as u32) << 16);
    let (names, relative, junction) = match long(0)? {
        TAG_JUNCTION => (16, false, true),
        TAG_SYMLINK => (20, long(16)? & SYMLINK_IS_RELATIVE != 0, false),
        _ => return Err(unreadable),
    };
    let from = names + short(8)?;
    let name = data.get(from..from + short(10)?).ok_or(unreadable)?;
    if name.is_empty() || name.len() % 2 != 0 {
        return Err(unreadable);
    }
    let units: Vec<u16> = name
        .chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]]))
        .collect();
    let name = String::from_utf16(&units).map_err(|_| unreadable)?;
    let away = |refused| match refused {
        Refusal::Remote(_) => Refusal::Remote(LINK_TO_SHARE),
        Refusal::Unclear(_) => refused,
    };
    if relative {
        if name.starts_with(r"\\") || name.starts_with("//") {
            return Err(Refusal::Remote(LINK_TO_SHARE));
        }
        if name.contains([':', '?', '/', '\0']) {
            return Err(unreadable);
        }
        return Ok(Target::Relative(name));
    }
    if let Some(rest) = name.strip_prefix(r"\??\") {
        let path = Place::read(rest).map_err(away)?;
        return Ok(Target::Absolute { path, junction });
    }
    if is_mapped(&name) || name.starts_with(r"\\") {
        return Err(Refusal::Remote(LINK_TO_SHARE));
    }
    Err(unreadable)
}

/// Find out where "path" leads. It has to be a full path as Windows reads it, with or without "\\?\".
pub(crate) fn follow(disk: &impl Disk, path: &str) -> Result<Leads, Refusal> {
    let start = match path.strip_prefix(r"\\?\") {
        Some(plain) => Place::read(plain)?,
        None if path.starts_with(r"\\") && !path.starts_with(r"\\.\") => {
            return Err(Refusal::Remote(LEADS_AWAY));
        }
        None => Place::read(path)?,
    };
    let mut walk = Walk {
        disk,
        at: Place {
            volume: start.volume.clone(),
            names: Vec::new(),
        },
        left: VecDeque::new(),
        links: 0,
        inside: None,
        floor: None,
    };
    match walk.enter(start, false)? {
        Some(end) => Ok(end),
        None => walk.run(),
    }
}

/// One name that is still to be looked at, and whether a link named it.
struct Step {
    name: String,
    linked: bool,
}

struct Walk<'a, D> {
    disk: &'a D,
    /// What was looked at already. No link is in it.
    at: Place,
    left: VecDeque<Step>,
    links: usize,
    /// Set while the target of a junction or substituted drive is walked: how many names are left behind the target.
    inside: Option<usize>,
    /// Set behind a junction or substituted drive: how many names of "at" are its target. Windows reads a relative link
    /// there from the path it came by, so one that climbs higher can mean another file than the walk finds.
    floor: Option<usize>,
}

impl<D: Disk> Walk<'_, D> {
    fn count_link(&mut self) -> Result<(), Refusal> {
        self.links += 1;
        if self.links > MAX_LINKS {
            return Err(Refusal::Unclear(TOO_MANY_LINKS));
        }
        Ok(())
    }

    fn push(&mut self, names: Vec<String>, linked: bool) {
        for name in names.into_iter().rev() {
            self.left.push_front(Step { name, linked });
        }
    }

    /// Go on at the root of a drive or volume, with the names of "place" before those that are left. The answer is the
    /// end of the walk when a link leads to a drive that is not there.
    fn enter(&mut self, mut place: Place, mut linked: bool) -> Result<Option<Leads>, Refusal> {
        loop {
            self.push(std::mem::take(&mut place.names), linked);
            let unknown = Refusal::Unclear(DRIVE_UNKNOWN);
            let device = match self.disk.device(&place.volume) {
                Ok(device) => device,
                Err(error) if linked && error.raw_os_error() == Some(NO_SUCH_DEVICE) => {
                    return Ok(Some(Leads::Nowhere));
                }
                Err(_) => return Err(unknown),
            };
            if is_mapped(&device) {
                return Err(Refusal::Remote(NETWORK_DRIVE));
            }
            if let Some(folder) = device.strip_prefix(r"\??\") {
                // A substituted drive. It stands for a folder.
                self.count_link()?;
                self.inside.get_or_insert(self.left.len());
                linked = true;
                place = Place::read(folder).map_err(|refused| match refused {
                    Refusal::Remote(_) => Refusal::Remote(NETWORK_DRIVE),
                    Refusal::Unclear(_) => unknown,
                })?;
                continue;
            }
            let name = strip_device(&device).ok_or(unknown)?;
            if name.is_empty() || name.contains('\\') {
                return Err(unknown);
            }
            self.at = place;
            return match self.disk.drive_type(&self.at.plain_root()) {
                DRIVE_REMOTE => Err(Refusal::Remote(NETWORK_DRIVE)),
                kind if LOCAL_DRIVES.contains(&kind) => Ok(None),
                _ => Err(unknown),
            };
        }
    }

    fn run(mut self) -> Result<Leads, Refusal> {
        loop {
            if self.inside == Some(self.left.len()) {
                self.inside = None;
                self.floor = Some(self.at.names.len());
            }
            let there = self.at.names.len();
            let Some(step) = self.left.pop_front() else {
                return self.confirm(there, Leads::Here(self.at.text()));
            };
            self.at.names.push(step.name);
            match self.disk.look(&self.at.text()) {
                Ok(Entry::Plain) => {}
                Ok(Entry::Link(data)) => {
                    self.count_link()?;
                    self.at.names.pop();
                    if let Some(end) = self.go_to(read_link(&data)?)? {
                        return Ok(end);
                    }
                }
                Err(error) => {
                    let code = error.raw_os_error().map_or(0, i32::cast_unsigned);
                    if NOTHING_THERE.contains(&code) {
                        let left = self.left.drain(..).map(|step| step.name);
                        self.at.names.extend(left);
                        let end = if step.linked {
                            Leads::Nowhere
                        } else {
                            Leads::Missing(self.at.text())
                        };
                        return self.confirm(there, end);
                    }
                    let closed = there == 0 && crate::windows_paths::unavailable_volume(code);
                    if closed && self.is_locked() {
                        return Ok(Leads::Locked);
                    }
                    return Err(Refusal::Unclear(UNREADABLE));
                }
            }
        }
    }

    fn go_to(&mut self, target: Target) -> Result<Option<Leads>, Refusal> {
        let text = match target {
            Target::Absolute { path, junction } => {
                if junction {
                    self.inside.get_or_insert(self.left.len());
                } else {
                    // Windows starts anew here, and so does the reading of relative links.
                    (self.inside, self.floor) = (None, None);
                }
                return self.enter(path, true);
            }
            Target::Relative(text) => text,
        };
        let from_root = text.starts_with('\\');
        if self.inside.is_some() || (from_root && self.floor.is_some()) {
            return Err(Refusal::Unclear(LINK_AMBIGUOUS));
        }
        let mut kept = if from_root { 0 } else { self.at.names.len() };
        let mut names: Vec<String> = Vec::new();
        for name in text.split('\\') {
            match name {
                "" | "." => {}
                ".." if names.pop().is_some() => {}
                ".." if kept > self.floor.unwrap_or(0) => kept -= 1,
                ".." => return Err(Refusal::Unclear(LINK_AMBIGUOUS)),
                _ if is_clear(name) => names.push(name.to_owned()),
                _ => return Err(Refusal::Unclear(NAME_UNCLEAR)),
            }
        }
        self.at.names.truncate(kept);
        self.push(names, true);
        Ok(None)
    }

    /// Ask the system under which name it has the deepest of the first "there" names that this user can open. This finds
    /// what no link shows, such as a drive that a filter moved elsewhere.
    fn confirm(&self, there: usize, end: Leads) -> Result<Leads, Refusal> {
        for depth in (0..=there).rev() {
            let path = Place {
                volume: self.at.volume.clone(),
                names: self.at.names[..depth].to_vec(),
            };
            match self.disk.device_path(&path.text()) {
                Ok(Some(name)) if is_network_device(&name) => {
                    return Err(Refusal::Remote(LEADS_AWAY));
                }
                Ok(Some(name)) if strip_device(&name).is_some() => return Ok(end),
                Ok(None) => {}
                Ok(Some(_)) | Err(_) => return Err(Refusal::Unclear(UNREADABLE)),
            }
        }
        if self.is_locked() {
            return Ok(Leads::Locked);
        }
        Err(Refusal::Unclear(UNREADABLE))
    }

    /// Only the drive that the path itself names, because only that one is dropped from the grants later.
    fn is_locked(&self) -> bool {
        self.links == 0 && self.disk.is_unavailable(&self.at.plain_root())
    }
}

#[cfg(test)]
#[path = "windows_links_tests.rs"]
mod tests;
