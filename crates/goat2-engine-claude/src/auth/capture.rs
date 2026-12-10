use super::*;

/// True for a sign-in page the app may open: `https`, a host that is one of [SIGN_IN_HOSTS] or a
/// subdomain of one, no user info and no port, printable ASCII without spaces, quotes, angle
/// brackets, braces, pipes, carets, backslashes or backticks, at most [MAX_SIGN_IN_URL_BYTES].
pub(crate) fn valid_sign_in_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    if url.len() > MAX_SIGN_IN_URL_BYTES
        || !url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`{}|^".contains(&b))
    {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains(['@', ':']) {
        return false;
    }
    let host = authority.to_ascii_lowercase();
    let labels_ok = host
        .split('.')
        .all(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    labels_ok
        && SIGN_IN_HOSTS
            .iter()
            .any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

/// The first sign-in page on one terminal line, escapes (an OSC 8 hyperlink) removed first.
pub(crate) fn line_sign_in_url(line: &str) -> Option<String> {
    let line = goat2_engine_api::terminal_text::strip_ansi(line);
    let start = line.find("https://")?;
    let raw = line[start..]
        .split(|c: char| c.is_whitespace() || c.is_control() || "\"'<>`".contains(c))
        .next()?
        .trim_end_matches(|c: char| ".,;:)]}!".contains(c));
    valid_sign_in_url(raw).then(|| raw.to_owned())
}

/// The private folder holding the flow's `BROWSER` capture script; the script writes the page it
/// is given to `url` there (via `url.tmp` and a rename) and opens nothing. Removed with the flow.
pub(super) struct Capture {
    pub(super) dir: PathBuf,
    /// The `BROWSER` value.
    #[cfg_attr(not(any(unix, windows)), allow(dead_code))]
    pub(super) browser: String,
}

/// Characters a path in `BROWSER` must not hold: whitespace, controls, quotes and what cmd,
/// PowerShell or a POSIX shell reads specially.
pub(super) fn plain_path(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || "\"'%^&|<>!;$`*?()[]{}".contains(c))
}

impl Capture {
    /// None when the folder or script cannot be made, or its path is not [plain_path]; the
    /// printed page is then offered at once.
    #[cfg_attr(not(any(unix, windows)), allow(dead_code))]
    pub(super) fn new() -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("goat2-claude-login-{}", crate::util::uuid()));
        goat2_engine_api::private_fs::create_private_dir_all(&dir).ok()?;
        match Self::write_script(&dir) {
            Some(browser) => Some(Self { dir, browser }),
            None => {
                let _ = std::fs::remove_dir_all(&dir);
                None
            }
        }
    }

    /// Unix: Claude Code runs `BROWSER` as a program with the page as its one argument (no shell).
    /// The script finds its folder from `$0`, so no path is written into it.
    #[cfg(unix)]
    pub(super) fn write_script(dir: &std::path::Path) -> Option<String> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let script = dir.join("open-sign-in-page.sh");
        let path = script.to_str()?.to_owned();
        if !plain_path(&path) {
            return None;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&script)
            .ok()?;
        file.write_all(
            b"#!/bin/sh\n# GOAT sign-in: keeps the page Claude Code asks to open; opens nothing.\ndir=${0%/*}\nprintf '%s' \"$1\" > \"$dir/url.tmp\" && mv -f \"$dir/url.tmp\" \"$dir/url\"\n",
        )
        .ok()?;
        Some(path)
    }

    /// Windows: Claude Code runs `BROWSER` as a quoted program followed by arguments, with the page
    /// appended as one more argument (`"` written as `%22`). PowerShell `-File` hands it to the
    /// script as a literal string in `$args`, never as code; the script finds its folder from
    /// `$PSScriptRoot`. Both paths must be [plain_path] apart from the spaces of a quoted path. The
    /// page is the CLI's own percent-encoded URL; a launch that altered it leaves a page
    /// [valid_sign_in_url] refuses, and the printed page is offered after the grace.
    #[cfg(windows)]
    pub(super) fn write_script(dir: &std::path::Path) -> Option<String> {
        let root = std::env::var("SystemRoot").ok()?;
        let powershell =
            std::path::Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        if !powershell.is_file() {
            return None;
        }
        let script = dir.join("open-sign-in-page.ps1");
        let (powershell, path) = (powershell.to_str()?.to_owned(), script.to_str()?.to_owned());
        if ![&powershell, &path]
            .iter()
            .all(|p| plain_path(&p.replace(' ', "")))
        {
            return None;
        }
        std::fs::write(
            &script,
            "# GOAT sign-in: keeps the page Claude Code asks to open; opens nothing.\r\n$tmp = Join-Path $PSScriptRoot 'url.tmp'\r\n[System.IO.File]::WriteAllText($tmp, ($args -join ' '))\r\nMove-Item -LiteralPath $tmp -Destination (Join-Path $PSScriptRoot 'url') -Force\r\n",
        )
        .ok()?;
        Some(format!(
            "\"{powershell}\" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{path}\""
        ))
    }

    #[cfg(not(any(unix, windows)))]
    pub(super) fn write_script(_dir: &std::path::Path) -> Option<String> {
        None
    }

    /// The page the script kept, when it is a valid sign-in page.
    pub(super) fn url(&self) -> Option<String> {
        use std::io::Read;
        let mut text = String::new();
        std::fs::File::open(self.dir.join("url"))
            .ok()?
            .take(MAX_SIGN_IN_URL_BYTES as u64 + 1)
            .read_to_string(&mut text)
            .ok()?;
        let url = text.trim();
        valid_sign_in_url(url).then(|| url.to_owned())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
