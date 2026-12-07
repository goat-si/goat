use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

#[derive(Default)]
pub(super) struct Budget {
    pub(super) entries: usize,
    pub(super) bytes: usize,
}
impl Budget {
    pub(super) fn new(entries: usize, bytes: usize) -> Self {
        Self { entries, bytes }
    }
    pub(super) fn entry(&mut self) -> bool {
        if self.entries == 0 {
            false
        } else {
            self.entries -= 1;
            true
        }
    }
    pub(super) fn list(&mut self, path: &Path, limit: usize) -> Vec<String> {
        let Some(iter) = fs::read_dir(path).ok() else {
            return Vec::new();
        };
        let count = self.entries.min(limit);
        let mut names = Vec::new();
        for entry in iter.take(count) {
            self.entries -= 1;
            if let Ok(entry) = entry
                && let Some(name) = entry.file_name().to_str()
            {
                names.push(name.to_owned());
            }
        }
        names.sort();
        names
    }
    pub(super) fn read(&mut self, path: &Path, limit: usize) -> Option<String> {
        let max = self.bytes.min(limit);
        if max == 0 {
            return None;
        }
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > max as u64 {
            return None;
        }
        let file = File::open(path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut data = Vec::new();
        file.take(max as u64 + 1).read_to_end(&mut data).ok()?;
        self.bytes = self.bytes.saturating_sub(data.len());
        if data.len() > max {
            return None;
        }
        // Windows editors and PowerShell's UTF-8 writers start a file with a byte order mark, which
        // no JSON parser and no front matter reader accepts (fuck-powershell
        // `windows-utf8-bom-json-parse`): it is dropped, never part of the text.
        let text = String::from_utf8(data).ok()?;
        Some(match text.strip_prefix('\u{FEFF}') {
            Some(rest) => rest.to_owned(),
            None => text,
        })
    }
    pub(super) fn json(&mut self, path: &Path, limit: usize, lenient: bool) -> Option<Value> {
        let text = self.read(path, limit)?;
        if lenient {
            json5::from_str(&text).ok()
        } else {
            serde_json::from_str(&text).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Budget;

    /// fuck-powershell windows-utf8-bom-json-parse: a settings, manifest or skill file saved with a
    /// UTF-8 BOM reads like the same file without it.
    #[test]
    fn a_byte_order_mark_is_not_part_of_the_text() {
        let dir = std::env::temp_dir().join(format!("goat2-skills-bom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let strict = dir.join("plugin.json");
        std::fs::write(&strict, "\u{FEFF}{\"name\":\"p\"}").unwrap();
        let lenient = dir.join("settings.json");
        std::fs::write(&lenient, "\u{FEFF}{// note\n\"a\": 1,}").unwrap();
        let skill = dir.join("SKILL.md");
        std::fs::write(&skill, "\u{FEFF}---\nname: s\n---\n").unwrap();
        let mut budget = Budget::new(8, 65536);
        let strict_value = budget.json(&strict, 4096, false);
        let lenient_value = budget.json(&lenient, 4096, true);
        let skill_text = budget.read(&skill, 4096);
        // Only a leading mark goes.
        std::fs::write(&skill, "a\u{FEFF}b").unwrap();
        let inner = budget.read(&skill, 4096);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(strict_value, Some(serde_json::json!({"name": "p"})));
        assert_eq!(lenient_value, Some(serde_json::json!({"a": 1})));
        assert_eq!(skill_text.as_deref(), Some("---\nname: s\n---\n"));
        assert_eq!(inner.as_deref(), Some("a\u{FEFF}b"));
    }
}
