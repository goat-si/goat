//! The OS service definitions `up` installs and the names they go under, byte for byte as Go writes them
//! (pen/internal/cli/service.go render/fill, service_task.go renderTask/utf16File/taskName, pen/internal/state/names.go
//! LaunchdLabel/SystemdUnit/TaskPrefix). The templates are copies of pen/install/{pen.service,si.goat.pen.plist,
//! pen-task.xml} (a test pins them equal while Go's exist), so Phase 4c can delete pen/ without touching them.
//!
//! It also reads an installed definition back: the program it starts decides whether the service is this
//! implementation's ([Owner::Rust], a goat2-pen-rust of this channel) or anything else's ([Owner::Go]).

use std::path::Path;

use goat2_pen_proto::wire::ChannelTag;

use crate::pq_flag::quote;

// The unit and the plist end with a blank line in Go's files; the copies end at their last line (git's whitespace
// check) and get the blank line back here, so what is written stays Go's bytes.
pub(super) const SERVICE_UNIT: &str = concat!(include_str!("../../../install/pen.service"), "\n");
pub(super) const LAUNCHD_PLIST: &str =
    concat!(include_str!("../../../install/si.goat.pen.plist"), "\n");
pub(super) const TASK_XML: &str = include_str!("../../../install/pen-task.xml");

/// The launchd job: si.goat.goat2.pen or si.goat.goat2.dev.pen.
pub(super) fn launchd_label(ch: ChannelTag) -> &'static str {
    match ch {
        ChannelTag::Release => "si.goat.goat2.pen",
        ChannelTag::Dev => "si.goat.goat2.dev.pen",
    }
}

/// The systemd user unit: goat2-pen.service or goat2-dev-pen.service.
pub(super) fn systemd_unit(ch: ChannelTag) -> &'static str {
    match ch {
        ChannelTag::Release => "goat2-pen.service",
        ChannelTag::Dev => "goat2-dev-pen.service",
    }
}

/// The Windows logon task's prefix: goat2-pen- or goat2-dev-pen-.
fn task_prefix(ch: ChannelTag) -> &'static str {
    match ch {
        ChannelTag::Release => "goat2-pen-",
        ChannelTag::Dev => "goat2-dev-pen-",
    }
}

/// This channel's Rust executable name, without .exe (blueprint D1).
pub(super) fn rust_binary(ch: ChannelTag) -> &'static str {
    match ch {
        ChannelTag::Release => "goat2-pen-rust",
        ChannelTag::Dev => "goat2-dev-pen-rust",
    }
}

/// Whose service an installed definition is, by the program it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::verbs) enum Owner {
    /// It starts this channel's goat2-pen-rust: this implementation installed it.
    Rust,
    /// It starts anything else (Go's goat2-pen, a hand edit, or a program this build cannot read): stopped by `down`, never
    /// removed, and replaced only by an `up` that installs a service.
    Go,
}

/// The owner of a definition that starts `program` (None: it names no program this build can read).
pub(super) fn owner_of(ch: ChannelTag, program: Option<&str>) -> Owner {
    let Some(program) = program else {
        return Owner::Go;
    };
    // a Windows path is read on any OS (a task's Command), so both separators end the folder part
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let stem = name
        .len()
        .checked_sub(4)
        .filter(|&i| name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe"))
        .map_or(name, |i| &name[..i]);
    if stem.eq_ignore_ascii_case(rust_binary(ch)) {
        Owner::Rust
    } else {
        Owner::Go
    }
}

/// `fill`: a service template with this executable and the home folder, escaped for the file it goes into (XML text in
/// the plist, systemd's quoted word in the unit). A path with control characters, bytes that are not UTF-8 or (in a
/// unit) `$` cannot be written exactly and is refused.
pub(super) fn fill(
    tmpl: &str,
    plist: bool,
    exe: &Path,
    home: &Path,
    ch: ChannelTag,
) -> Result<String, String> {
    let refused = || {
        format!(
            "cannot write a service that starts {} exactly (control characters, bytes that are not UTF-8, or $ in a systemd unit); install pen under a path without them",
            quote(&exe.to_string_lossy())
        )
    };
    let (Some(exe_s), Some(home_s)) = (exe.to_str(), home.to_str()) else {
        return Err(refused());
    };
    let control = |s: &str| s.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f);
    if control(exe_s) || control(home_s) || (!plist && exe_s.contains('$')) {
        return Err(refused());
    }
    if plist {
        let state = goat2_pen_store::dirs::default_dir_in(ch, home);
        let state = state.to_str().ok_or_else(refused)?;
        return Ok(tmpl
            .replace("__PEN__", &xml_text(exe_s))
            .replace("__LABEL__", &xml_text(launchd_label(ch)))
            .replace("__STATE__", &xml_text(state)));
    }
    Ok(tmpl.replace("%h/.local/bin/goat2-pen", &systemd_word(exe_s)))
}

/// Go's `xml.EscapeText`.
pub(super) fn xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            c if in_xml_range(c) => out.push(c),
            _ => out.push('\u{fffd}'),
        }
    }
    out
}

/// Go's `isInCharacterRange`.
fn in_xml_range(c: char) -> bool {
    let r = c as u32;
    matches!(r, 0x09 | 0x0a | 0x0d | 0x20..=0xd7ff | 0xe000..=0xfffd | 0x1_0000..=0x10_ffff)
}

/// `systemdWord`: the ExecStart executable as one double-quoted word with `\\`, `\"` and `%%`.
pub(super) fn systemd_word(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    )
}

/// `renderTask`: the logon task definition. Task Scheduler expands %VAR% in the action's path with no escape, so a
/// path with % (or control characters, or bytes that are not UTF-8) is refused.
pub(super) fn render_task(exe: &Path, account: &str) -> Result<String, String> {
    let exe_s = exe.to_str().filter(|s| {
        !s.chars()
            .any(|c| (c as u32) < 0x20 || c as u32 == 0x7f || c == '%')
    });
    let Some(exe_s) = exe_s else {
        return Err(format!(
            "cannot write a task that starts {} exactly (%, control characters or bytes that are not UTF-8); install pen under a path without them",
            quote(&exe.to_string_lossy())
        ));
    };
    Ok(TASK_XML
        .replace("__PEN__", &xml_text(exe_s))
        .replace("__USER__", &xml_text(account)))
}

/// `utf16File`: UTF-16LE with a byte order mark (schtasks /XML refuses UTF-8).
pub(super) fn utf16_file(s: &str) -> Vec<u8> {
    let mut b = vec![0xff, 0xfe];
    for u in s.encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    b
}

/// Go's `strings.ToLower` rune by rune (`unicode.ToLower` maps one rune to one rune).
fn go_lower(s: &str) -> String {
    s.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

/// `taskName`: goat2-pen-<short name>-<hash> (goat2-dev-pen- for Dev): task names are machine-wide, and the hash of
/// the full account keeps two accounts with the same short name apart.
pub(super) fn task_name(ch: ChannelTag, account: &str) -> String {
    use sha2::Digest as _;
    let short = &account[account.rfind('\\').map_or(0, |i| i + 1)..];
    let mut name = String::new();
    let mut dash = false;
    for c in go_lower(short).chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            dash = false;
        } else if !dash {
            name.push('-');
            dash = true;
        }
    }
    let sum = sha2::Sha256::digest(go_lower(account).as_bytes());
    let hash: String = sum[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("{}{name}-{hash}", task_prefix(ch))
}

/// The text of XML character data read back (the five named entities and numeric references).
fn xml_unescape(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let end = tail.find(';')?;
        let entity = &tail[..end];
        let c = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let n = if let Some(hex) = entity.strip_prefix("#x").or(entity.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok()?
                } else {
                    entity.strip_prefix('#')?.parse().ok()?
                };
                char::from_u32(n)?
            }
        };
        out.push(c);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// The text of the first `<tag>…</tag>` at or after `from` in `xml`.
fn element_text(xml: &str, from: usize, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = from + xml.get(from..)?.find(&open)? + open.len();
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    xml_unescape(&xml[start..end])
}

/// The program a launchd plist starts: the first string of ProgramArguments.
pub(super) fn plist_program(plist: &str) -> Option<String> {
    let key = plist.find("<key>ProgramArguments</key>")?;
    let array = key + plist[key..].find("<array>")?;
    element_text(plist, array, "string")
}

/// The program a systemd unit's ExecStart= starts: a double-quoted word as [systemd_word] writes it, or a bare word
/// with %h for the home folder (pen/install/pen.service).
pub(super) fn unit_program(unit: &str, home: &Path) -> Option<String> {
    let line = unit.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
    if let Some(quoted) = line.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = quoted.chars();
        loop {
            match chars.next()? {
                '"' => return Some(out),
                '\\' => out.push(chars.next()?),
                '%' => {
                    if chars.next()? != '%' {
                        return None;
                    }
                    out.push('%');
                }
                c => out.push(c),
            }
        }
    }
    let word = line.split(' ').next().unwrap_or(line);
    Some(word.replace("%h", home.to_str()?).replace("%%", "%"))
}

/// The program a task definition's action starts (`schtasks /Query /XML` output).
/// NULs are dropped (schtasks may print UTF-16), and a quoted or padded path is read as the path.
pub(super) fn task_program(xml: &str) -> Option<String> {
    let command = element_text(&xml.replace('\0', ""), 0, "Command")?;
    let command = command.trim();
    let command = command
        .strip_prefix('"')
        .and_then(|c| c.strip_suffix('"'))
        .unwrap_or(command);
    Some(command.to_owned())
}
