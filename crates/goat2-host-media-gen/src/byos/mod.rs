// discipline-allow: test-bloat-ratio one case covers the checks of three CLIs, whose code is in files of their own
//! Subscription CLIs run in bounded process trees with closed stdin and teardown on drop.
//! Use the native Codex lookup on Windows. Confine output reads with anchored `openat`
//! and `O_NOFOLLOW` on Unix or canonical root and reparse checks on Windows.
//! Check file type, byte limits and magic bytes before accepting media.

pub mod antigravity_cli;
pub mod codex_cli;
pub mod grok_cli;
pub mod grok_cli_video;
pub mod grok_launch;
pub mod probe;
pub mod video_backend;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use goat2_contracts::{
    MEDIA_GENERATED_IMAGE_MAX_BYTES, MEDIA_GENERATED_VIDEO_MAX_BYTES, MediaCliAuthState,
};
use goat2_engine_api::path_env::resolve_program;
use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, ProcessTree, spawn_locked};
use goat2_engine_api::vault_fence::{ProgramFence, start_program};

use crate::error::MediaGenError;
use crate::inputs::{
    AdmittedMediaInput, read_confined_file_under_root, sniff_image_mime, sniff_video_mime,
};

#[derive(Debug, Clone)]
pub struct CliCommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env_remove: Vec<String>,
    pub env_remove_prefixes: Vec<String>,
    pub env_set: BTreeMap<String, String>,
    pub timeout: Duration,
}

#[derive(Debug, Clone)]
pub struct CliCommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CliCommandOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

/// The program of a CLI that a check may start, or what the check says without a start.
pub(crate) fn to_check(
    runner: &dyn ByosCliRunner,
    program: &str,
) -> Result<PathBuf, MediaCliAuthState> {
    let path = runner
        .which(program)
        .ok_or(MediaCliAuthState::NotInstalled)?;
    // macOS would ask a person about it. No agent gets its route then, and the row of the provider says what to press.
    if goat2_engine_api::macos_asks::would_ask(&path) {
        return Err(MediaCliAuthState::NotSignedIn);
    }
    Ok(path)
}

pub(crate) fn signed_in_state(signed_in: bool) -> MediaCliAuthState {
    if signed_in {
        MediaCliAuthState::SignedIn
    } else {
        MediaCliAuthState::NotSignedIn
    }
}

/// Dependency-injection seam for official BYOS CLI subprocesses.
#[async_trait]
pub trait ByosCliRunner: Send + Sync {
    /// Return the resolved executable path when `program` is installed on `PATH`.
    fn which(&self, program: &str) -> Option<PathBuf>;

    /// Execute `spec` with hard timeout and kill-on-drop process-tree teardown.
    async fn run(&self, spec: CliCommandSpec) -> Result<CliCommandOutput, MediaGenError>;
}

#[derive(Debug, Default)]
pub struct SystemByosCliRunner;

#[async_trait]
impl ByosCliRunner for SystemByosCliRunner {
    fn which(&self, program: &str) -> Option<PathBuf> {
        #[cfg(windows)]
        if program == "codex" {
            return goat2_engine_codex::windows_program::default_cli_path().ok();
        }
        let path_env = std::env::var_os("PATH");
        let resolved = resolve_program(Path::new(program), path_env.as_deref(), None).ok()?;
        // An absolute program (a pinned binary) comes back as written: it must exist.
        if Path::new(program).is_absolute() && !resolved.is_file() {
            return None;
        }
        Some(resolved)
    }

    async fn run(&self, spec: CliCommandSpec) -> Result<CliCommandOutput, MediaGenError> {
        let path_env = std::env::var_os("PATH");
        let resolved = resolve_program(
            Path::new(&spec.program),
            path_env.as_deref(),
            spec.cwd.as_deref(),
        )
        .map_err(|_| {
            MediaGenError::AuthMissing(format!(
                "CLI '{}' is not installed or not found on PATH.",
                spec.program
            ))
        })?;

        let mut cmd = tokio::process::Command::new(&resolved);
        cmd.args(&spec.args).no_console_window();
        if let Some(cwd) = &spec.cwd {
            cmd.current_dir(cwd);
        }
        // Always scrub inherited GOAT host runtime secrets/identity before spawning external CLIs.
        for (key, _) in std::env::vars_os() {
            if let Some(k) = key.to_str() {
                let upper = k.to_ascii_uppercase();
                let is_goat_host_var = upper.starts_with("GOAT2_")
                    || upper == "ELECTRON_RUN_AS_NODE"
                    || spec
                        .env_remove_prefixes
                        .iter()
                        .any(|prefix| upper.starts_with(&prefix.to_ascii_uppercase()))
                    || spec
                        .env_remove
                        .iter()
                        .any(|exact| exact.eq_ignore_ascii_case(k));
                if is_goat_host_var {
                    cmd.env_remove(k);
                }
            }
        }
        for key in &spec.env_remove {
            cmd.env_remove(key);
        }
        for (k, v) in &spec.env_set {
            cmd.env(k, v);
        }

        // Agents control the prompt and working directory, so apply the Vault fence.
        let kind = ProgramFence::Helper {
            home: None,
            folder: spec.cwd.clone(),
        };
        let started = start_program(&kind, cmd, |cmd| {
            cmd.stdin(Stdio::null());
            ProcessTree::spawn(cmd, |c| spawn_locked(|| c.spawn()))
        });
        let started = started.await.map_err(|e| {
            MediaGenError::Provider(format!("Failed to start '{}': {e}", spec.program))
        })?;
        let (mut child, tree) = (started.child, started.tree);
        drop(child.stdin.take());

        let output = match tokio::time::timeout(spec.timeout, tree.wait_with_output(child)).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => {
                return Err(MediaGenError::Provider(format!(
                    "Failed waiting for '{}': {e}",
                    spec.program
                )));
            }
            Err(_) => {
                return Err(MediaGenError::Timeout(format!(
                    "CLI '{}' timed out after {}s.",
                    spec.program,
                    spec.timeout.as_secs()
                )));
            }
        };

        Ok(CliCommandOutput {
            exit_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Validate that a provider-returned thread/conversation id is a safe single path segment.
pub(crate) fn is_safe_single_segment(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && !raw.starts_with('.')
        && !raw.contains("..")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Stage one already-admitted image into `<workdir>/inputs/<stem>.<ext>`.
pub(crate) fn stage_named_image(
    workdir: &Path,
    stem: &str,
    img: &AdmittedMediaInput,
) -> Result<PathBuf, MediaGenError> {
    if !is_safe_single_segment(stem) {
        return Err(MediaGenError::PathDenied(
            "Staged CLI input filename segment is invalid.".into(),
        ));
    }
    let dir = workdir.join("inputs");
    std::fs::create_dir_all(&dir)
        .map_err(|e| MediaGenError::Storage(format!("Failed to prepare CLI input folder: {e}")))?;
    let ext = match img.mime_type {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    };
    let path = dir.join(format!("{stem}.{ext}"));
    std::fs::write(&path, &img.bytes)
        .map_err(|e| MediaGenError::Storage(format!("Failed to write staged input image: {e}")))?;
    Ok(path)
}

/// Stage already-admitted reference images into `<workdir>/inputs/ref_<idx>.<ext>`.
pub(crate) fn stage_reference_images(
    workdir: &Path,
    references: &[AdmittedMediaInput],
) -> Result<Vec<PathBuf>, MediaGenError> {
    if references.is_empty() {
        return Ok(Vec::new());
    }
    let dir = workdir.join("inputs");
    std::fs::create_dir_all(&dir)
        .map_err(|e| MediaGenError::Storage(format!("Failed to prepare CLI input folder: {e}")))?;
    let mut staged = Vec::with_capacity(references.len());
    for (idx, img) in references.iter().enumerate() {
        let ext = match img.mime_type {
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "png",
        };
        let path = dir.join(format!("ref_{idx}.{ext}"));
        std::fs::write(&path, &img.bytes).map_err(|e| {
            MediaGenError::Storage(format!("Failed to write staged reference image: {e}"))
        })?;
        staged.push(path);
    }
    Ok(staged)
}

struct GeneratedMediaSpec {
    extensions: &'static [&'static str],
    max_bytes: usize,
    sniff: fn(&[u8]) -> Option<&'static str>,
    invalid_segment_msg: &'static str,
    invalid_mime_msg: &'static str,
}

fn find_and_read_generated_media(
    root: &Path,
    sub_segments: &[String],
    not_before: Option<SystemTime>,
    spec: &GeneratedMediaSpec,
) -> Result<Option<(Vec<u8>, &'static str)>, MediaGenError> {
    let mut dir = root.to_path_buf();
    for seg in sub_segments {
        if !is_safe_single_segment(seg) {
            return Err(MediaGenError::PathDenied(spec.invalid_segment_msg.into()));
        }
        dir.push(seg);
    }
    let entries = match std::fs::read_dir(&dir) {
        Ok(it) => it,
        Err(_) => return Ok(None),
    };
    let mut best: Option<(SystemTime, String)> = None;
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if !spec.extensions.iter().any(|ext| lower.ends_with(ext)) {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if let Some(floor) = not_before
            && mtime < floor
        {
            continue;
        }
        if best.as_ref().is_none_or(|(prev, _)| mtime >= *prev) {
            best = Some((mtime, name));
        }
    }
    let Some((_, file_name)) = best else {
        return Ok(None);
    };
    let mut segments = sub_segments.to_vec();
    segments.push(file_name);
    let bytes = read_confined_file_under_root(root, &segments, spec.max_bytes)?;
    let mime = (spec.sniff)(&bytes)
        .ok_or_else(|| MediaGenError::Provider(spec.invalid_mime_msg.into()))?;
    Ok(Some((bytes, mime)))
}

/// Read the newest confined image modified at or after `not_before` and verify its signature.
pub(crate) fn find_and_read_generated_image(
    root: &Path,
    sub_segments: &[String],
    not_before: Option<SystemTime>,
) -> Result<Option<(Vec<u8>, &'static str)>, MediaGenError> {
    find_and_read_generated_media(
        root,
        sub_segments,
        not_before,
        &GeneratedMediaSpec {
            extensions: &[".png", ".webp", ".jpg", ".jpeg"],
            max_bytes: MEDIA_GENERATED_IMAGE_MAX_BYTES,
            sniff: sniff_image_mime,
            invalid_segment_msg: "Generated image directory segment is invalid.",
            invalid_mime_msg: "CLI generated file is not a supported raster image.",
        },
    )
}

/// Read the newest confined video modified at or after `not_before` and verify its container.
pub(crate) fn find_and_read_generated_video(
    root: &Path,
    sub_segments: &[String],
    not_before: Option<SystemTime>,
) -> Result<Option<(Vec<u8>, &'static str)>, MediaGenError> {
    find_and_read_generated_media(
        root,
        sub_segments,
        not_before,
        &GeneratedMediaSpec {
            extensions: &[".mp4", ".webm", ".mov"],
            max_bytes: MEDIA_GENERATED_VIDEO_MAX_BYTES,
            sniff: sniff_video_mime,
            invalid_segment_msg: "Generated video directory segment is invalid.",
            invalid_mime_msg: "CLI generated file is not a valid MP4, WebM, or MOV video.",
        },
    )
}

/// Match standalone status codes only, excluding timestamps, decimals, durations and UUIDs.
pub(crate) fn contains_http_status_code(text: &str, code: &str) -> bool {
    if code.is_empty() {
        return false;
    }
    let bytes = text.as_bytes();
    let is_token_char = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
    let mut offset = 0;
    while let Some(rel) = text[offset..].find(code) {
        let start = offset + rel;
        let end = start + code.len();
        let prev_ok = start == 0 || !is_token_char(bytes[start - 1]);
        let next_ok = end == bytes.len() || !is_token_char(bytes[end]);
        if prev_ok && next_ok {
            return true;
        }
        offset = start + code.len();
    }
    false
}

pub(crate) fn user_home_dir() -> Option<PathBuf> {
    goat2_engine_api::home::home_dir()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    use super::*;

    /// The CLIs that a check started. All are installed and signed in.
    #[derive(Default)]
    struct Starts(Mutex<BTreeSet<String>>);

    #[async_trait]
    impl ByosCliRunner for Starts {
        fn which(&self, program: &str) -> Option<PathBuf> {
            Some(Path::new("/byos-checks").join(program))
        }

        async fn run(&self, spec: CliCommandSpec) -> Result<CliCommandOutput, MediaGenError> {
            self.0.lock().unwrap().insert(spec.program);
            Ok(CliCommandOutput {
                exit_code: Some(0),
                stdout: "Logged in".into(),
                stderr: String::new(),
            })
        }
    }

    /// A session asks for the tools that are ready when it starts, so a check must not bring up the question of macOS.
    #[tokio::test]
    async fn a_check_starts_no_cli_that_macos_asks_about() {
        use goat2_engine_api::macos_asks::test_support::ask_about;

        let starts = Starts::default();
        let grok = grok_launch::GrokCliLaunch::resolve(Path::new("/byos-checks/data"), None);
        let check = || async {
            let states = [
                codex_cli::probe(&starts).await,
                antigravity_cli::probe(&starts).await,
                grok_launch::probe(&starts, &grok).await,
            ];
            (states, std::mem::take(&mut *starts.0.lock().unwrap()))
        };
        let asks = ["codex", "agy", "grok"].map(|name| ask_about(&starts.which(name).unwrap()));
        let (states, started) = check().await;
        assert_eq!(states, [const { MediaCliAuthState::NotSignedIn }; 3]);
        assert!(started.is_empty(), "{started:?}");
        drop(asks);
        let started = check().await.1;
        assert_eq!(started.len(), 3, "{started:?}");
    }
}
