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
            if let Ok(entry) = entry {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(name.to_owned());
                }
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
        String::from_utf8(data).ok()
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
