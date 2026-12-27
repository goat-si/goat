//! The Agent Skills Cursor reads for a workspace: `<cwd>/.cursor/skills` and the skills of its
//! config folder, one `<folder>/SKILL.md` each. Only the header is read, within fixed limits, and a
//! link is followed only while it stays inside its own skills folder.

use std::collections::HashSet;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

use goat2_contracts::ServerProviderSkill;
use goat2_engine_api::ProviderTarget;

/// Folder entries looked at in one skills folder.
const MAX_ENTRIES: usize = 1024;
/// Skills listed for one workspace.
const MAX_SKILLS: usize = 256;
/// The part of a SKILL.md that must hold its header.
const MAX_HEADER: u64 = 64 * 1024;
const MAX_NAME: usize = 256;
const MAX_DESCRIPTION: usize = 1024;

/// The skills of `cwd` for one instance. The project's copy of a name wins over the account's.
pub(crate) fn discover(target: &ProviderTarget, cwd: &Path) -> Vec<ServerProviderSkill> {
    let mut roots = Vec::new();
    // A relative folder would be read against the host's own working directory.
    if cwd.is_absolute() {
        roots.push((
            cwd.join(".cursor").join("skills"),
            cwd.to_owned(),
            "project",
        ));
    }
    if let Some(config) = config_dir(target) {
        roots.push((config.join("skills"), config, "user"));
    }
    let mut names = HashSet::new();
    let mut files = HashSet::new();
    let mut skills = Vec::new();
    for (folder, inside, scope) in roots {
        for (skill, file) in in_folder(&folder, &inside, scope) {
            if skills.len() == MAX_SKILLS {
                return skills;
            }
            if files.insert(file) && names.insert(skill.name.to_lowercase()) {
                skills.push(skill);
            }
        }
    }
    skills
}

/// The config folder the CLI uses for this instance: the private one of an instance with its own
/// home, else `CURSOR_CONFIG_DIR`, `$XDG_CONFIG_HOME/cursor` or `~/.cursor` as its process sees them.
fn config_dir(target: &ProviderTarget) -> Option<PathBuf> {
    if target.home.is_some() {
        return crate::args::config_dir(Some(target)).ok().flatten();
    }
    let launch = crate::args::base_launch(target.launch.as_ref(), None);
    let var = |name: &str| -> Option<PathBuf> {
        crate::unified::child_var(&launch, name)
            .filter(|value: &OsString| !value.to_string_lossy().trim().is_empty())
            .map(PathBuf::from)
    };
    var("CURSOR_CONFIG_DIR")
        .or_else(|| var("XDG_CONFIG_HOME").map(|dir| dir.join("cursor")))
        .or_else(|| {
            let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            var(home).map(|dir| dir.join(".cursor"))
        })
        .filter(|dir| dir.is_absolute())
}

/// The skills of one folder in name order, with each one's real file. `inside` is the workspace or
/// config folder: a skills folder that leads out of it is not read.
fn in_folder(folder: &Path, inside: &Path, scope: &str) -> Vec<(ServerProviderSkill, PathBuf)> {
    let (Ok(root), Ok(inside)) = (folder.canonicalize(), inside.canonicalize()) else {
        return Vec::new();
    };
    if !root.starts_with(&inside) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut entries: Vec<OsString> = entries
        .take(MAX_ENTRIES)
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .collect();
    entries.sort();
    entries
        .into_iter()
        .filter_map(|entry| {
            let file = root.join(&entry).join("SKILL.md").canonicalize().ok()?;
            if !file.starts_with(&root) {
                return None;
            }
            let header = read_header(&file)?;
            let entry = entry.to_str()?;
            let name = header.name.unwrap_or_else(|| entry.to_owned());
            valid_name(&name).then(|| {
                let skill = ServerProviderSkill {
                    name,
                    description: header.description,
                    path: folder
                        .join(entry)
                        .join("SKILL.md")
                        .to_string_lossy()
                        .into_owned(),
                    scope: Some(scope.to_owned()),
                    enabled: true,
                    display_name: None,
                    short_description: None,
                    user_invocation_only: header.user_invocation_only,
                    user_invocable: header.user_invocable,
                };
                (skill, file)
            })
        })
        .take(MAX_SKILLS)
        .collect()
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

#[derive(Debug, Default, PartialEq)]
struct Header {
    name: Option<String>,
    description: Option<String>,
    user_invocation_only: Option<bool>,
    user_invocable: Option<bool>,
}

/// `file`, a canonical path, opened without following a link anywhere on it: something else put in
/// its place since the path was checked is refused, and a pipe is not waited on.
#[cfg(unix)]
fn open(file: &Path) -> std::io::Result<std::fs::File> {
    use goat2_engine_api::tool_media::anchored;
    let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidInput);
    let folder = anchored::open_root(file.parent().ok_or_else(invalid)?)?;
    let name = file.file_name().and_then(|name| name.to_str());
    anchored::open_file_at(&folder, name.ok_or_else(invalid)?)
}

#[cfg(windows)]
fn open(file: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(file)?;
    // The path still leads where it did when it was checked, with no link on the way.
    if goat2_engine_api::private_fs::is_link_or_reparse_point(&opened.metadata()?)
        || file.canonicalize()? != file
    {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(opened)
}

fn read_header(file: &Path) -> Option<Header> {
    let file = open(file).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_HEADER).read_to_end(&mut bytes).ok()?;
    parse_header(&String::from_utf8_lossy(&bytes))
}

/// The fields GOAT shows from a `---` header. No header is a skill named by its folder. A header
/// that does not end within [MAX_HEADER] is no skill.
fn parse_header(text: &str) -> Option<Header> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Some(Header::default());
    }
    let lines: Vec<&str> = lines.map(str::trim_end).collect();
    let end = lines.iter().position(|line| *line == "---")?;
    let mut header = Header::default();
    let mut lines = lines[..end].iter().copied().peekable();
    while let Some(line) = lines.next() {
        // Nested values belong to a key GOAT does not read.
        if line.starts_with([' ', '\t', '#']) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let mut block = Vec::new();
        while let Some(next) = lines.next_if(|l| l.is_empty() || l.starts_with([' ', '\t'])) {
            block.push(next.trim());
        }
        let flag = || value.parse::<bool>().ok();
        match key.trim() {
            "name" => header.name = scalar(value, &[]),
            "description" => {
                header.description =
                    scalar(value, &block).map(|text| text.chars().take(MAX_DESCRIPTION).collect());
            }
            "disable-model-invocation" => header.user_invocation_only = flag(),
            "user-invocable" => header.user_invocable = flag(),
            _ => {}
        }
    }
    Some(header)
}

/// A YAML text value: plain, quoted, or with its text on the indented lines below it, which are
/// joined with spaces (kept apart for `|`).
fn scalar(value: &str, block: &[&str]) -> Option<String> {
    let text = if value.starts_with('|') {
        block.join("\n")
    } else {
        let first = if value.starts_with('>') { "" } else { value };
        std::iter::once(first)
            .chain(block.iter().copied())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let text = text.trim();
    let text = ['"', '\'']
        .into_iter()
        .find_map(|quote| text.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(text)
        .trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, folder: &str, text: &str) {
        std::fs::create_dir_all(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join("SKILL.md"), text).unwrap();
    }

    fn names(root: &Path, inside: &Path) -> Vec<String> {
        in_folder(root, inside, "project")
            .into_iter()
            .map(|(skill, _)| skill.name)
            .collect()
    }

    #[test]
    fn headers_are_read_in_their_usual_forms() {
        let header = |name: Option<&str>, description: Option<&str>| {
            Some(Header {
                name: name.map(str::to_owned),
                description: description.map(str::to_owned),
                ..Header::default()
            })
        };
        for (text, expected) in [
            ("just a body", header(None, None)),
            (
                "---\r\nname: \"a\"\r\ndescription: 'It: works'\r\n---\r\n",
                header(Some("a"), Some("It: works")),
            ),
            (
                "\u{feff}---\nname: a\ndescription: >-\n  one\n  two\nmetadata:\n  name: other\n---\n",
                header(Some("a"), Some("one two")),
            ),
            (
                "---\ndescription: |\n  one\n  two\nname: a\n---\n",
                header(Some("a"), Some("one\ntwo")),
            ),
            ("---\nname: a\n", None),
        ] {
            assert_eq!(parse_header(text), expected, "{text:?}");
        }
        let flags = parse_header(
            "---\nname: a\ndisable-model-invocation: true\nuser-invocable: false\n---\n",
        )
        .unwrap();
        assert_eq!(flags.user_invocation_only, Some(true));
        assert_eq!(flags.user_invocable, Some(false));
    }

    #[test]
    fn the_scan_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("skills");
        for n in 0..MAX_SKILLS + 3 {
            write(&root, &format!("s{n:04}"), "body");
        }
        // Its header does not end within the part that is read.
        let long = format!(
            "---\nname: long\nx: {}\n---\n",
            "y".repeat(MAX_HEADER as usize)
        );
        write(&root, "a-long", &long);
        // A long body is fine.
        let body = format!("---\nname: body\n---\n{}", "y".repeat(MAX_HEADER as usize));
        write(&root, "b-body", &body);
        std::fs::write(root.join("README.md"), "no folder").unwrap();
        let names = names(&root, dir.path());
        assert_eq!(names.len(), MAX_SKILLS);
        assert_eq!(names[..2], ["body", "s0000"]);
    }

    #[cfg(unix)]
    #[test]
    fn links_never_lead_out_of_the_skills_folder() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        let root = work.join(".cursor/skills");
        let outside = dir.path().join("outside");
        write(&root, "real", "body");
        write(&outside, "secret", "---\nname: secret\n---\n");
        symlink(outside.join("secret"), root.join("linked-folder")).unwrap();
        std::fs::create_dir_all(root.join("linked-file")).unwrap();
        symlink(
            outside.join("secret/SKILL.md"),
            root.join("linked-file/SKILL.md"),
        )
        .unwrap();
        symlink(&root, root.join("loop")).unwrap();
        symlink(root.join("real"), root.join("same")).unwrap();
        let found = in_folder(&root, &work, "project");
        let names: Vec<_> = found.iter().map(|(skill, _)| skill.name.as_str()).collect();
        assert_eq!(names, ["real", "same"]);
        assert_eq!(found[0].1, found[1].1, "one file, listed once by discover");

        // The whole folder as a link out of the workspace.
        let other = dir.path().join("other");
        std::fs::create_dir_all(other.join(".cursor")).unwrap();
        symlink(&outside, other.join(".cursor/skills")).unwrap();
        assert!(in_folder(&other.join(".cursor/skills"), &other, "project").is_empty());
    }

    /// What a swap between the check and the read leads to: a link on the way or a pipe in place of
    /// the file is refused, and never waited on.
    #[cfg(unix)]
    #[test]
    fn a_file_swapped_after_the_check_is_not_read() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        write(&base, "outside", "---\nname: secret\n---\n");
        assert!(read_header(&base.join("outside/SKILL.md")).is_some());
        symlink(base.join("outside"), base.join("folder")).unwrap();
        assert_eq!(read_header(&base.join("folder/SKILL.md")), None);
        std::fs::create_dir(base.join("file")).unwrap();
        symlink(base.join("outside/SKILL.md"), base.join("file/SKILL.md")).unwrap();
        assert_eq!(read_header(&base.join("file/SKILL.md")), None);
        std::fs::create_dir(base.join("pipe")).unwrap();
        let pipe = base.join("pipe/SKILL.md");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let (done, answer) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(read_header(&pipe)));
        assert_eq!(
            answer.recv_timeout(std::time::Duration::from_secs(10)),
            Ok(None)
        );
    }
}
