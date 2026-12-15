//! Task Scheduler output parsing, based on the Windows capture in `fixtures/`.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// A completed manager command. Keep both streams and the numeric exit code for
/// fail-closed handling of the captured schtasks not-found response.
#[derive(Debug)]
pub struct CommandOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// The scheduler command seam; real commands and scripted tests share it.
pub trait Runner {
    fn run(&self, program: &str, args: &[&str], timeout: Duration)
    -> Result<CommandOutput, String>;
}

/// Run a scheduler command with bounded execution and byte-preserving output.
pub struct ProcessRunner;

impl Runner for ProcessRunner {
    fn run(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<CommandOutput, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("scheduler runtime: {e}"))?;
        rt.block_on(async {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            // powershell.exe and schtasks.exe from System32 on Windows, never the current folder
            // or PATH (#4763); every other program and every program on Unix by its name.
            let mut command =
                tokio::process::Command::new(crate::windows_system::system_tool(program));
            command.no_console_window();
            command
                .args(args)
                .kill_on_drop(true)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
            let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
                .map_err(|e| format!("{program}: {e}"))?;
            let output = tokio::time::timeout(timeout, child.wait_with_output())
                .await
                .map_err(|_| format!("{program} timed out"))?
                .map_err(|e| format!("{program}: {e}"))?;
            Ok(CommandOutput {
                code: output.status.code(),
                stdout: output.stdout,
                stderr: output.stderr,
            })
        })
    }
}

/// The answer of `windows::task_xml_script`: `absent` is no task, `xml:<base64 of UTF-16LE>` its
/// definition. Anything else (another exit code, extra lines, bad base64 or UTF-16) refuses.
pub fn parse_com_xml(code: Option<i32>, stdout: &[u8]) -> Result<Option<String>, String> {
    use base64::Engine as _;
    const REFUSE: &str = "cannot inspect scheduled task; refusing change";
    if code != Some(0) {
        return Err(REFUSE.into());
    }
    let text = std::str::from_utf8(stdout).map_err(|_| REFUSE)?;
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines.next().ok_or(REFUSE)?;
    if lines.next().is_some() {
        return Err(REFUSE.into());
    }
    if line == "absent" {
        return Ok(None);
    }
    let encoded = line.strip_prefix("xml:").ok_or(REFUSE)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| REFUSE)?;
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return Err(REFUSE.into());
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    String::from_utf16(&units)
        .map(Some)
        .map_err(|_| REFUSE.into())
}

/// Decode schtasks output: XML queries may use UTF-8 despite declaring UTF-16,
/// or contain UTF-16LE with or without a byte-order mark.
pub fn decode_output(bytes: &[u8]) -> Result<String, String> {
    let utf16 =
        bytes.starts_with(&[0xff, 0xfe]) || (bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0);
    if utf16 {
        let bytes = bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes);
        if !bytes.len().is_multiple_of(2) {
            return Err("odd-length UTF-16 output".into());
        }
        let units: Vec<_> = bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        String::from_utf16(&units).map_err(|_| "invalid UTF-16 output".into())
    } else {
        std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 output".into())
    }
}

/// State and enabled flag from the COM query's `"<[int]State> <Enabled>"` line (TASK_STATE 1 disabled,
/// 3 ready, 4 running; digits and True/False in every UI language); reject anything else.
pub fn parse_task_state(output: &str) -> Result<(bool, bool), String> {
    let mut lines = output.lines().map(str::trim).filter(|s| !s.is_empty());
    let line = lines.next().ok_or("missing task state")?;
    if lines.next().is_some() {
        return Err("ambiguous task state".into());
    }
    let (state, enabled) = line.split_once(' ').ok_or("invalid task state")?;
    let running = match state {
        "4" => true,
        "1" | "3" => false,
        _ => return Err("unknown task state".into()),
    };
    let enabled = match enabled {
        "True" => true,
        "False" => false,
        _ => return Err("unknown task enabled state".into()),
    };
    Ok((running, enabled))
}

/// Parse the COM query's sole EnginePID. An empty result means no running instance.
pub fn parse_engine_pid(output: &str) -> Result<Option<u32>, String> {
    let mut lines = output.lines().map(str::trim).filter(|s| !s.is_empty());
    let Some(first) = lines.next() else {
        return Ok(None);
    };
    let pid = first.parse::<u32>().map_err(|_| "invalid task EnginePID")?;
    if pid == 0 || lines.next().is_some() {
        return Err("ambiguous task EnginePID".into());
    }
    Ok(Some(pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    const CAPTURE: &str = include_str!("fixtures/schtasks-windows-capture.txt");

    #[test]
    fn captured_com_task_state_and_rejections() {
        let part = CAPTURE.split_once("## COM task state:").unwrap().1;
        let mut outputs = part
            .lines()
            .filter_map(|l| l.strip_prefix("## stdout: "))
            .map(|l| l.replace("\\r\\n", "\r\n"));
        // \GOAT 2\goat2-host and \pen-user-2ccbd9f2, both running and enabled.
        assert_eq!(
            parse_task_state(&outputs.next().unwrap()).unwrap(),
            (true, true)
        );
        assert_eq!(
            parse_task_state(&outputs.next().unwrap()).unwrap(),
            (true, true)
        );
        assert_eq!(parse_task_state("3 True\r\n").unwrap(), (false, true));
        assert_eq!(parse_task_state("1 False").unwrap(), (false, false));
        for bad in [
            "",
            "2 True",
            "4 Yes",
            "4",
            "4 True\r\n3 True",
            "실행 중 True",
        ] {
            assert!(parse_task_state(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn utf8_and_utf16_xml_query_decoding() {
        let xml = CAPTURE
            .split_once("<?xml")
            .unwrap()
            .1
            .split_once("## (end of XML")
            .unwrap()
            .0
            .trim_end();
        let xml = format!("<?xml{xml}");
        assert_eq!(decode_output(xml.as_bytes()).unwrap(), xml);
        let bytes = super::super::task_xml_utf16(&xml);
        assert_eq!(decode_output(&bytes).unwrap(), xml);
        assert_eq!(decode_output(&bytes[2..]).unwrap(), xml);
        assert!(decode_output(&[0xff, 0xfe, 1]).is_err());
    }

    #[test]
    fn com_pid_must_be_single_nonzero_integer() {
        assert_eq!(parse_engine_pid("6684\r\n").unwrap(), Some(6684));
        assert_eq!(parse_engine_pid("").unwrap(), None);
        assert!(parse_engine_pid("6684\n1234").is_err());
        assert!(parse_engine_pid("0").is_err());
    }

    #[test]
    fn com_xml_answer_is_absent_or_one_base64_definition() {
        use base64::Engine as _;
        let xml = "<Task><Description>data-dir=C:\\Users\\사용자\\.goat2</Description></Task>";
        let utf16: Vec<u8> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let line = format!(
            "xml:{}\r\n",
            base64::engine::general_purpose::STANDARD.encode(&utf16)
        );
        assert_eq!(
            parse_com_xml(Some(0), line.as_bytes()).unwrap().as_deref(),
            Some(xml)
        );
        assert_eq!(parse_com_xml(Some(0), b"absent\r\n").unwrap(), None);
        for (code, out) in [
            (Some(1), b"absent".as_slice()),
            (None, b"absent".as_slice()),
            (Some(0), b"".as_slice()),
            (Some(0), b"present".as_slice()),
            (Some(0), b"absent\r\nabsent".as_slice()),
            (Some(0), b"xml:not base64!".as_slice()),
            (Some(0), b"xml:QQ==".as_slice()),
            (Some(0), b"xml:".as_slice()),
            // An unpaired surrogate is not text.
            (Some(0), b"xml:ANg=".as_slice()),
            (Some(0), &[0xC7, 0xD1]),
        ] {
            assert!(parse_com_xml(code, out).is_err(), "{code:?} {out:?}");
        }
    }
}

/// Strict XML subset used for inspecting scheduler definitions; unsupported XML fails closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attrs: std::collections::BTreeMap<String, String>,
    pub children: Vec<XmlElement>,
    pub text: String,
}

struct XmlParser<'a> {
    rest: &'a str,
}

impl<'a> XmlParser<'a> {
    fn space(&mut self) {
        self.rest = self.rest.trim_start_matches([' ', '\t', '\r', '\n']);
    }
    fn take(&mut self, prefix: &str) -> bool {
        if let Some(rest) = self.rest.strip_prefix(prefix) {
            self.rest = rest;
            true
        } else {
            false
        }
    }
    fn name(&mut self) -> Result<String, String> {
        let len = self
            .rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-' | b'.'))
            .count();
        if len == 0
            || !self.rest.as_bytes()[0].is_ascii_alphabetic()
                && !matches!(self.rest.as_bytes()[0], b'_' | b':')
        {
            return Err("invalid XML name".into());
        }
        let (name, rest) = self.rest.split_at(len);
        self.rest = rest;
        Ok(name.to_owned())
    }
    fn quoted(&mut self) -> Result<String, String> {
        let quote = self
            .rest
            .chars()
            .next()
            .filter(|c| matches!(c, '\'' | '"'))
            .ok_or("missing XML attribute quote")?;
        self.rest = &self.rest[1..];
        let end = self.rest.find(quote).ok_or("unterminated XML attribute")?;
        let value = &self.rest[..end];
        if value.contains('<') {
            return Err("invalid XML attribute".into());
        }
        self.rest = &self.rest[end + 1..];
        xml_decode(value)
    }
    fn attributes(
        &mut self,
        end: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, String> {
        let mut attrs = std::collections::BTreeMap::new();
        loop {
            let before = self.rest.len();
            self.space();
            if self.rest.starts_with(end) || end == ">" && self.rest.starts_with("/>") {
                break;
            }
            if before == self.rest.len() {
                return Err("missing XML attribute separator".into());
            }
            let name = self.name()?;
            self.space();
            if !self.take("=") {
                return Err("missing XML attribute equals".into());
            }
            self.space();
            let value = self.quoted()?;
            if attrs.insert(name, value).is_some() {
                return Err("duplicate XML attribute".into());
            }
        }
        Ok(attrs)
    }
    fn element(&mut self, depth: usize) -> Result<XmlElement, String> {
        if depth > 64 || !self.take("<") {
            return Err("invalid XML element".into());
        }
        let name = self.name()?;
        let attrs = self.attributes(">")?;
        let mut element = XmlElement {
            name,
            attrs,
            children: Vec::new(),
            text: String::new(),
        };
        if self.take("/>") {
            return Ok(element);
        }
        if !self.take(">") {
            return Err("unterminated XML start tag".into());
        }
        loop {
            if self.take("</") {
                let closing = self.name()?;
                self.space();
                if closing != element.name || !self.take(">") {
                    return Err("mismatched XML close tag".into());
                }
                return Ok(element);
            }
            if self.rest.is_empty() {
                return Err("unclosed XML element".into());
            }
            if self.rest.starts_with('<') {
                element.children.push(self.element(depth + 1)?);
            } else {
                let end = self.rest.find('<').unwrap_or(self.rest.len());
                element.text.push_str(&xml_decode(&self.rest[..end])?);
                self.rest = &self.rest[end..];
            }
        }
    }
}

fn xml_decode(value: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        rest = &rest[index + 1..];
        let end = rest.find(';').ok_or("unterminated XML entity")?;
        let entity = &rest[..end];
        let c = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = if let Some(hex) = entity.strip_prefix("#x") {
                    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("invalid XML character reference".into());
                    }
                    u32::from_str_radix(hex, 16)
                } else if let Some(dec) = entity.strip_prefix('#') {
                    if dec.is_empty() || !dec.bytes().all(|b| b.is_ascii_digit()) {
                        return Err("invalid XML character reference".into());
                    }
                    dec.parse()
                } else {
                    return Err("unknown XML entity".into());
                };
                char::from_u32(number.map_err(|_| "invalid XML character reference")?)
                    .ok_or("invalid XML character reference")?
            }
        };
        out.push(c);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    if out.chars().any(|c| {
        !matches!(c, '\t' | '\n' | '\r') && (c < ' ' || c == '\u{fffe}' || c == '\u{ffff}')
    }) || out.contains("]]>")
    {
        return Err("invalid XML character".into());
    }
    Ok(out)
}

/// Compare a scheduler task with the rendered definition, allowing element order to differ.
/// Task Scheduler resolves the principal account to its SID, while the logon trigger retains
/// the account name. All attributes and children are checked to avoid overlooking extra actions.
pub fn verify_xml_owned(
    xml: &str,
    spec: &super::Spec,
    account: &str,
    sid: &str,
) -> Result<(), String> {
    verify_named_task(
        xml,
        spec,
        account,
        sid,
        &super::windows_task_name(&spec.data_dir),
    )
}

pub(super) fn verify_named_task(
    xml: &str,
    spec: &super::Spec,
    account: &str,
    sid: &str,
    name: &str,
) -> Result<(), String> {
    if sid.is_empty() {
        return Err("missing account SID".into());
    }
    let mut actual = parse_xml(xml)?;
    let mut expected = parse_xml(&super::render_named_task(spec, account, name)?)?;
    plain_task_commands(&mut actual);
    plain_task_commands(&mut expected);
    let principal = expected
        .children
        .iter_mut()
        .find(|e| e.name == "Principals")
        .and_then(|e| e.children.iter_mut().find(|e| e.name == "Principal"))
        .and_then(|e| e.children.iter_mut().find(|e| e.name == "UserId"))
        .ok_or("missing rendered principal")?;
    principal.text = sid.to_owned();
    // Task Scheduler and people write an account and a path in any case (#4763): every UserId and
    // the task's command compare ignoring case; every other element stays exact.
    fold_case(&mut actual, &["UserId", "Command"]);
    fold_case(&mut expected, &["UserId", "Command"]);
    if !xml_equal(&actual, &expected, "") {
        return Err("foreign or changed scheduled task; refusing change".into());
    }
    Ok(())
}

/// Extract the sole task command; the caller must still verify the entire definition.
pub fn task_executable(xml: &str) -> Result<std::path::PathBuf, String> {
    let root = parse_xml(xml)?;
    let mut node = &root;
    for name in ["Actions", "Exec", "Command"] {
        let mut matches = node.children.iter().filter(|child| child.name == name);
        node = matches.next().ok_or("missing task command")?;
        if matches.next().is_some() {
            return Err("ambiguous task command".into());
        }
    }
    if !node.children.is_empty() || node.text.is_empty() {
        return Err("invalid task command".into());
    }
    Ok(node.text.clone().into())
}

/// The plain Win32 form of a local verbatim path (`\\?\C:\a\b.exe` -> `C:\a\b.exe`).
/// `std::fs::canonicalize` answers verbatim paths on Windows, while Task Scheduler, installers
/// and people write plain ones: a task's command is compared and written in this form so both name
/// one executable. Any other path (plain, UNC, verbatim UNC, device) is returned unchanged. Pure
/// string logic, tested on every OS.
pub fn plain_windows_path(path: &Path) -> PathBuf {
    let Some(rest) = path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) else {
        return path.to_path_buf();
    };
    let bytes = rest.as_bytes();
    let local_drive =
        bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    if local_drive {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Writes every `Actions/Exec/Command` of a parsed task in its [plain_windows_path] form.
fn plain_task_commands(task: &mut XmlElement) {
    let commands = task
        .children
        .iter_mut()
        .filter(|e| e.name == "Actions")
        .flat_map(|actions| actions.children.iter_mut().filter(|e| e.name == "Exec"))
        .flat_map(|exec| exec.children.iter_mut().filter(|e| e.name == "Command"));
    for command in commands {
        command.text = plain_windows_path(Path::new(&command.text))
            .to_string_lossy()
            .into_owned();
    }
}

/// Folds the case of every element named in `names`, at any depth, as Windows compares names
/// (crate::windows_system::fold_windows_case).
fn fold_case(element: &mut XmlElement, names: &[&str]) {
    if names.contains(&element.name.as_str()) {
        element.text = crate::windows_system::fold_windows_case(&element.text);
    }
    for child in &mut element.children {
        fold_case(child, names);
    }
}

fn xml_equal(a: &XmlElement, b: &XmlElement, parent: &str) -> bool {
    if a.name != b.name || a.attrs != b.attrs {
        return false;
    }
    if b.children.is_empty() {
        if !a.children.is_empty() {
            return false;
        }
        return a.text == b.text;
    }
    if !a.text.trim().is_empty() || !b.text.trim().is_empty() {
        return false;
    }
    let mut used = vec![false; b.children.len()];
    let path = format!("{parent}/{}", b.name);
    for child in &a.children {
        let Some(index) = b
            .children
            .iter()
            .enumerate()
            .position(|(i, candidate)| !used[i] && xml_equal(child, candidate, &path))
        else {
            return false;
        };
        used[index] = true;
    }
    b.children
        .iter()
        .enumerate()
        .all(|(i, child)| used[i] || optional_default(&path, &child.name))
}

// Only values that Task Scheduler may omit because they equal its default. In particular,
// AllowHardTerminate=false is required: its default is true, so absence must not authorize a stop.
fn optional_default(parent: &str, name: &str) -> bool {
    matches!(
        (parent, name),
        ("/Task/Triggers/LogonTrigger", "Enabled")
            | ("/Task/Principals/Principal", "RunLevel")
            | (
                "/Task/Settings",
                "MultipleInstancesPolicy"
                    | "StartWhenAvailable"
                    | "RunOnlyIfNetworkAvailable"
                    | "AllowStartOnDemand"
                    | "Enabled"
                    | "Hidden"
                    | "RunOnlyIfIdle"
                    | "WakeToRun"
            )
            | ("/Task/Settings/IdleSettings", "RestartOnIdle")
    )
}

/// Parse one scheduler XML document with no DTD, comments or processing instructions.
pub fn parse_xml(input: &str) -> Result<XmlElement, String> {
    if input.len() > 1024 * 1024 {
        return Err("XML document too large".into());
    }
    let mut p = XmlParser {
        rest: input.strip_prefix('\u{feff}').unwrap_or(input),
    };
    p.space();
    if p.take("<?xml") {
        let attrs = p.attributes("?>")?;
        if !p.take("?>")
            || attrs.get("version").map(String::as_str) != Some("1.0")
            || attrs
                .keys()
                .any(|k| !matches!(k.as_str(), "version" | "encoding" | "standalone"))
        {
            return Err("invalid XML declaration".into());
        }
        p.space();
    }
    let root = p.element(0)?;
    p.space();
    if !p.rest.is_empty() {
        return Err("trailing XML content".into());
    }
    Ok(root)
}

#[cfg(test)]
mod xml_tests {
    use super::*;
    const CAPTURE: &str = include_str!("fixtures/schtasks-windows-capture.txt");

    fn spec() -> super::super::Spec {
        use super::super::tests::abs;
        super::super::Spec {
            exe: abs("/opt/a&b/goat2-host.exe"),
            data_dir: abs("/home/test/data"),
            port: 0,
            path_env: "/bin".into(),
        }
    }

    /// A task written with the verbatim canonical path (older builds) and one written with the plain
    /// path (this build, the installer) both verify; another file in either form does not.
    #[cfg(windows)]
    #[test]
    fn a_task_command_verifies_in_either_windows_form_only_for_the_same_file() {
        let spec = |exe: &str| super::super::Spec {
            exe: PathBuf::from(exe),
            data_dir: PathBuf::from(r"C:\Users\u\.goat2"),
            port: 0,
            path_env: String::new(),
        };
        let verbatim = r"\\?\C:\Users\u\AppData\Local\goat2-host\versions\v\goat2-host.exe";
        let plain = r"C:\Users\u\AppData\Local\goat2-host\versions\v\goat2-host.exe";
        let other = r"\\?\C:\Users\u\AppData\Local\goat2-host\versions\w\goat2-host.exe";
        let unc = r"\\?\UNC\srv\share\versions\v\goat2-host.exe";
        for (written, expected) in [(verbatim, plain), (plain, verbatim), (plain, plain)] {
            let xml = super::super::render_task(&spec(written), "S").unwrap();
            assert!(
                verify_xml_owned(&xml, &spec(expected), "S", "S").is_ok(),
                "{written} vs {expected}"
            );
        }
        for (written, expected) in [(other, plain), (unc, plain)] {
            let xml = super::super::render_task(&spec(written), "S").unwrap();
            assert!(
                verify_xml_owned(&xml, &spec(expected), "S", "S").is_err(),
                "{written} vs {expected}"
            );
        }
    }

    #[test]
    fn captured_pen_and_rendered_task() {
        // Exercised here on every OS; the Windows host compares task commands in this form.
        let plain = |raw: &str| {
            plain_windows_path(Path::new(raw))
                .to_string_lossy()
                .into_owned()
        };
        assert_eq!(
            plain(r"\\?\C:\Users\super\AppData\Local\goat2-host\versions\v\goat2-host.exe"),
            r"C:\Users\super\AppData\Local\goat2-host\versions\v\goat2-host.exe"
        );
        assert_eq!(plain(r"C:\a\goat2-host.exe"), r"C:\a\goat2-host.exe");
        // UNC and device namespaces are never rewritten: their plain form may name another file.
        assert_eq!(
            plain(r"\\?\UNC\srv\share\a.exe"),
            r"\\?\UNC\srv\share\a.exe"
        );
        assert_eq!(
            plain(r"\\?\GLOBALROOT\Device\x"),
            r"\\?\GLOBALROOT\Device\x"
        );
        assert_eq!(plain(r"\\?\C:"), r"\\?\C:");
        let mut task = parse_xml(
            r"<Task><Actions><Exec><Command>\\?\D:\g\goat2-host.exe</Command></Exec></Actions></Task>",
        )
        .unwrap();
        plain_task_commands(&mut task);
        assert_eq!(
            task_executable(&format!(
                "<Task><Actions><Exec><Command>{}</Command></Exec></Actions></Task>",
                task.children[0].children[0].children[0].text
            ))
            .unwrap(),
            PathBuf::from(r"D:\g\goat2-host.exe")
        );

        let xml = format!(
            "<?xml{}",
            CAPTURE
                .split_once("<?xml")
                .unwrap()
                .1
                .split_once("## (end of XML")
                .unwrap()
                .0
                .trim_end()
        );
        assert_eq!(parse_xml(&xml).unwrap().name, "Task");
        assert!(verify_xml_owned(&xml, &spec(), "DOMAIN\\user", "S-1-5-21-123").is_err());
        let rendered = super::super::render_task(&spec(), "DOMAIN\\user").unwrap();
        assert!(verify_xml_owned(&rendered, &spec(), "DOMAIN\\user", "DOMAIN\\user").is_ok());
        let sid_xml = rendered.replacen(
            "<Principal id=\"Author\">\n      <UserId>DOMAIN\\user</UserId>",
            "<Principal id=\"Author\">\n      <UserId>S-1-5-21-123</UserId>",
            1,
        );
        assert!(verify_xml_owned(&sid_xml, &spec(), "DOMAIN\\user", "S-1-5-21-123").is_ok());
        assert!(
            verify_xml_owned(
                &rendered.replace("goat2-host.exe", "foreign.exe"),
                &spec(),
                "DOMAIN\\user",
                "DOMAIN\\user"
            )
            .is_err()
        );
        assert!(
            verify_xml_owned(
                &rendered.replace("--wait", "--evil"),
                &spec(),
                "DOMAIN\\user",
                "DOMAIN\\user"
            )
            .is_err()
        );
    }

    #[test]
    fn windows_defaults_may_be_omitted_but_changes_and_extra_actions_refuse() {
        let xml = super::super::render_task(&spec(), "SID").unwrap();
        let normalized = [
            "<Enabled>true</Enabled>",
            "<RunLevel>LeastPrivilege</RunLevel>",
            "<StartWhenAvailable>false</StartWhenAvailable>",
            "<RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>",
            "<AllowStartOnDemand>true</AllowStartOnDemand>",
            "<Hidden>false</Hidden>",
            "<RunOnlyIfIdle>false</RunOnlyIfIdle>",
            "<WakeToRun>false</WakeToRun>",
        ]
        .iter()
        .fold(xml.clone(), |s, item| s.replace(item, ""));
        assert!(verify_xml_owned(&normalized, &spec(), "SID", "SID").is_ok());
        for bad in [
            normalized.replace(
                "</Actions>",
                "<Exec><Command>foreign</Command></Exec></Actions>",
            ),
            normalized.replace("</Triggers>", "<BootTrigger/></Triggers>"),
            normalized.replace(
                "<StopIfGoingOnBatteries>false",
                "<StopIfGoingOnBatteries>true",
            ),
            normalized.replace("<AllowHardTerminate>false</AllowHardTerminate>", ""),
            normalized.replace("<AllowHardTerminate>false", "<AllowHardTerminate>true"),
        ] {
            assert!(verify_xml_owned(&bad, &spec(), "SID", "SID").is_err());
        }
    }

    #[test]
    fn xml_subset_rejects_unsafe_or_ambiguous_input() {
        for xml in [
            "<!DOCTYPE Task><Task/>",
            "<Task>&other;</Task>",
            "<Task><![CDATA[x]]></Task>",
            "<Task><?pi?></Task>",
            "<Task><!--comment--></Task>",
            "<Task><a></Task>",
            "<Task><a>",
            "<Task a='1' a=\"2\"/>",
            "prefix<Task/>",
            "<Task/>trailing",
            "<Task/><Task/>",
            "<Task>&#0;</Task>",
            "<Task>&#xD800;</Task>",
            "<Task>&#x+20;</Task>",
            "<Task a='one'b='two'/>",
            "<Task>]]></Task>",
        ] {
            assert!(parse_xml(xml).is_err(), "accepted {xml:?}");
        }
        let tree = parse_xml(
            "<?xml version='1.0'?><Task a='&apos;'>&quot;hi&quot; &amp; &#65; &#x41;</Task>",
        )
        .unwrap();
        assert_eq!(tree.attrs["a"], "'");
        assert_eq!(tree.text, "\"hi\" & A A");
    }
}
