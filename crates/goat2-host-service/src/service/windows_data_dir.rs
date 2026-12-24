//! Registered data directory spelling (#4763) and task identity. A change of default profile
//! can turn the old default into a custom directory or vice versa. Keep its existing unit name
//! for both the scheduled task and the stable junction, even across a profile change.
//!
//! A task's name and stable-path junction come from a hash of the data dir text
//! ([super::unit_base]), and Windows paths ignore case: `c:\\users\\alice\\.goat2` and
//! `C:\\Users\\Alice\\.goat2` are one folder but two hashes, so a command typed in the other case found
//! no task and `service install` registered a second one. Renaming existing tasks would orphan every
//! install, so the hash stays; instead each Windows entry first adopts the spelling recorded in a
//! `\\GOAT 2\\` task's description (`data-dir=<path>`, written by [super::render_task]) when it is the
//! same folder in another case. The description is only a hint: the adopted spelling then goes
//! through the full ownership check, so a foreign task with a matching description is still refused.

use super::task::Runner;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Prints `d:` and the base64 UTF-16LE name, NUL and description of every task in `\\GOAT 2\\` (hidden ones
/// included); nothing when the folder does not exist; throws (non-zero exit) on any other failure.
pub fn descriptions_script() -> &'static str {
    "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); try { $f=$s.GetFolder('\\GOAT 2') } catch { $e=$_.Exception; while ($e.InnerException) { $e=$e.InnerException }; if ($e.HResult -eq -2147024894 -or $e.HResult -eq -2147024893) { exit 0 } else { throw } }; foreach ($t in $f.GetTasks(1)) { 'd:' + [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes(($t.Name + [char]0 + [string]$t.Definition.RegistrationInfo.Description))) }"
}

/// The descriptions [descriptions_script] printed. Any other line refuses.
pub fn parse_descriptions(code: Option<i32>, stdout: &[u8]) -> Result<Vec<String>, String> {
    use base64::Engine as _;
    const REFUSE: &str = "cannot read the GOAT 2 scheduled tasks; refusing change";
    if code != Some(0) {
        return Err(REFUSE.into());
    }
    let text = std::str::from_utf8(stdout).map_err(|_| REFUSE)?;
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let encoded = line.strip_prefix("d:").ok_or(REFUSE)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| REFUSE)?;
        if !bytes.len().is_multiple_of(2) {
            return Err(REFUSE.into());
        }
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        out.push(String::from_utf16(&units).map_err(|_| REFUSE)?);
    }
    Ok(out)
}

/// A Scheduler name is a hint only. Never use an arbitrary task name as a junction component.
pub(super) struct Registration {
    pub(super) dir: PathBuf,
    pub(super) unit: String,
}

impl Registration {
    pub(super) fn new(dir: &Path) -> Self {
        Self {
            dir: dir.into(),
            unit: super::unit_base(dir),
        }
    }

    pub(super) fn name(&self) -> String {
        format!("\\GOAT 2\\{}", self.unit)
    }
}

pub(super) fn select(dir: &Path, records: &[String]) -> Result<Registration, String> {
    let mut registration = Registration::new(dir);
    let mut occupied = false;
    let mut found = false;
    let prefix = format!("{}: data-dir=", super::MARKER);
    for record in records {
        let (unit, description) = record.split_once('\0').ok_or("missing task name")?;
        let Some(path) = description.strip_prefix(&prefix) else {
            continue;
        };
        if !crate::windows_system::same_path_text(path, &dir.to_string_lossy(), true) {
            occupied |= unit.eq_ignore_ascii_case("goat2-host");
            continue;
        }
        if found {
            return Err("more than one GOAT 2 scheduled task serves this directory".into());
        }
        found = true;
        registration.dir = PathBuf::from(path);
        if unit != "goat2-host"
            && unit != format!("goat2-host-{}", super::path_hash(&registration.dir))
        {
            return Err("unexpected GOAT 2 scheduled task name".into());
        }
        registration.unit = unit.into();
    }
    if !found && occupied {
        registration.unit = format!("goat2-host-{}", super::path_hash(dir));
    }
    Ok(registration)
}

/// The records of every task in GOAT's Task Scheduler folder ([descriptions_script]). Writes nothing.
pub(super) fn records(runner: &dyn Runner) -> Result<Vec<String>, String> {
    let out = runner.run(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &super::windows::encode_script(descriptions_script()),
        ],
        Duration::from_secs(20),
    )?;
    parse_descriptions(out.code, &out.stdout)
}

pub(super) fn adopt(runner: &dyn Runner, dir: &Path) -> Result<Registration, String> {
    select(dir, &records(runner)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::task;
    use base64::Engine as _;

    fn pick_spelling(dir: &str, descriptions: &[String]) -> Result<Option<String>, String> {
        let records = descriptions
            .iter()
            .map(|d| format!("goat2-host\0{d}"))
            .collect::<Vec<_>>();
        let registered = select(Path::new(dir), &records)?;
        Ok((registered.dir != Path::new(dir))
            .then(|| registered.dir.to_string_lossy().into_owned()))
    }

    fn described(dir: &str) -> String {
        format!("{}: data-dir={dir}", super::super::MARKER)
    }

    #[test]
    fn the_one_recorded_spelling_of_the_same_folder_is_adopted() {
        let recorded = vec![
            described(r"C:\Users\Alice\.goat2"),
            described(r"D:\other"),
            "someone else's task".to_owned(),
        ];
        assert_eq!(
            pick_spelling(r"c:\users\alice\.goat2", &recorded).unwrap(),
            Some(r"C:\Users\Alice\.goat2".to_owned())
        );
        assert_eq!(
            pick_spelling(r"C:\Users\Alice\.goat2", &recorded).unwrap(),
            None
        );
        assert_eq!(pick_spelling(r"E:\new", &recorded).unwrap(), None);
        // The marker is required: a description that merely ends in the path is not ours.
        let foreign = vec![format!("data-dir={}", r"C:\Users\Alice\.goat2")];
        assert_eq!(
            pick_spelling(r"c:\users\alice\.goat2", &foreign).unwrap(),
            None
        );
    }

    #[test]
    fn two_spellings_of_one_folder_refuse_unless_the_given_one_is_recorded() {
        let recorded = vec![
            described(r"C:\Users\Alice\.goat2"),
            described(r"c:\USERS\alice\.goat2"),
        ];
        let err = pick_spelling(r"c:\users\alice\.goat2", &recorded).unwrap_err();
        assert!(err.contains("more than one"), "{err}");
        // Even the exact spelling refuses while another task serves the same folder (review P2).
        assert!(pick_spelling(r"c:\USERS\alice\.goat2", &recorded).is_err());
    }

    #[test]
    fn descriptions_arrive_as_base64_lines() {
        let text = described(r"C:\Users\사용자\.goat2");
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let line = format!(
            "d:{}\r\nd:\r\n",
            base64::engine::general_purpose::STANDARD.encode(utf16)
        );
        assert_eq!(
            parse_descriptions(Some(0), line.as_bytes()).unwrap(),
            [text, String::new()]
        );
        assert_eq!(
            parse_descriptions(Some(0), b"").unwrap(),
            Vec::<String>::new()
        );
        assert!(parse_descriptions(Some(1), b"").is_err());
        assert!(parse_descriptions(Some(0), b"C:\\x").is_err());
        assert!(parse_descriptions(Some(0), b"d:QQ==").is_err());
    }

    /// The adopted spelling comes from the scheduler answer, through the runner seam.
    #[test]
    fn adopt_reads_the_scheduler_and_falls_back_to_the_given_dir() {
        struct Answer(Vec<u8>);
        impl Runner for Answer {
            fn run(
                &self,
                program: &str,
                _: &[&str],
                _: Duration,
            ) -> Result<task::CommandOutput, String> {
                assert_eq!(program, "powershell.exe");
                Ok(task::CommandOutput {
                    code: Some(0),
                    stdout: self.0.clone(),
                    stderr: Vec::new(),
                })
            }
        }
        let text = format!("goat2-host\0{}", described(r"C:\Data\GOAT"));
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let answer = Answer(
            format!(
                "d:{}",
                base64::engine::general_purpose::STANDARD.encode(utf16)
            )
            .into_bytes(),
        );
        assert_eq!(
            adopt(&answer, Path::new(r"c:\data\goat")).unwrap().dir,
            PathBuf::from(r"C:\Data\GOAT")
        );
        assert_eq!(
            adopt(&Answer(Vec::new()), Path::new(r"c:\data\goat"))
                .unwrap()
                .dir,
            PathBuf::from(r"c:\data\goat")
        );
    }
}
