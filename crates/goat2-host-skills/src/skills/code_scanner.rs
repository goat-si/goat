//! Deterministic static scanner for imported/untrusted skills and plugins.
//! Detects `JSON.parse(...)`-unpacked fields flowing into dynamic code execution sinks
//! (`eval`, `new Function`, `vm.runInThisContext`, `vm.runInNewContext`, `vm.runInContext`)
//! while filtering noisy 1-2 character minified identifiers.

mod analyze;
mod lexer;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_host_kit::regular_file::{SymlinkPolicy, is_link_like, read_regular_bounded};
use serde::{Deserialize, Serialize};

use self::analyze::{analyze_tokens, dedup_findings};
use self::lexer::lex_js;

/// Bump whenever detection rules change to invalidate cached skill scan results.
pub const SCANNER_VERSION: u32 = 1;

pub(super) const RULE_JSON_PARSE_PACKED_CODE: &str = "json_parse_packed_code";
/// Minimum identifier length tracked across statements (filters 1-2 char minified names).
pub(super) const MIN_TRACKED_IDENT_LEN: usize = 3;
const MAX_SCAN_FILES: usize = 64;
const MAX_SCAN_DEPTH: usize = 4;
const MAX_SCAN_FILE_BYTES: usize = 256 * 1024;
const MAX_SCAN_CACHE_ENTRIES: usize = 512;

const SCANNED_EXTENSIONS: &[&str] = &["md", "js", "mjs", "cjs", "ts", "mts", "cts", "jsx", "tsx"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SinkKind {
    Eval,
    NewFunction,
    VmRunInThisContext,
    VmRunInNewContext,
    VmRunInContext,
}

impl SinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eval => "eval",
            Self::NewFunction => "new Function",
            Self::VmRunInThisContext => "vm.runInThisContext",
            Self::VmRunInNewContext => "vm.runInNewContext",
            Self::VmRunInContext => "vm.runInContext",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Critical,
    High,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeScanFinding {
    pub rule_id: String,
    pub severity: FindingSeverity,
    pub sink: SinkKind,
    pub source_identifier: String,
    pub sink_expression: String,
    pub file: String,
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillScanReport {
    pub scanner_version: u32,
    pub target: String,
    pub quarantined: bool,
    pub approved: bool,
    pub files_scanned: usize,
    pub findings: Vec<CodeScanFinding>,
}

impl SkillScanReport {
    pub fn clean(target: impl Into<String>, files_scanned: usize) -> Self {
        Self {
            scanner_version: SCANNER_VERSION,
            target: target.into(),
            quarantined: false,
            approved: false,
            files_scanned,
            findings: Vec::new(),
        }
    }

    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    /// Formats a deterministic, human-readable summary of the scan outcome.
    pub fn format_report(&self) -> String {
        if self.findings.is_empty() {
            return format!(
                "skill scan v{} clean: {} ({} file(s) scanned)",
                self.scanner_version, self.target, self.files_scanned
            );
        }
        let status = if self.quarantined {
            "QUARANTINED"
        } else {
            "APPROVED"
        };
        let mut lines = vec![format!(
            "skill scan v{} {}: {} ({} finding(s) across {} file(s))",
            self.scanner_version,
            status,
            self.target,
            self.findings.len(),
            self.files_scanned
        )];
        for finding in &self.findings {
            lines.push(format!(
                "  {}:{} [{}] {} <- {}: {}",
                finding.file,
                finding.line,
                finding.rule_id,
                finding.sink.as_str(),
                finding.source_identifier,
                finding.message
            ));
        }
        lines.join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ScanCacheKey {
    path: PathBuf,
    content_hash: String,
    scanner_version: u32,
}

/// Bounded in-memory cache of skill security scan reports keyed by content hash and scanner version.
#[derive(Debug, Default)]
pub struct SkillScanCache {
    entries: Mutex<HashMap<ScanCacheKey, SkillScanReport>>,
}

impl SkillScanCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a cached report for `(path, content_hash, SCANNER_VERSION)` or scans and caches it.
    pub fn get_or_scan(
        &self,
        path: &Path,
        content_hash: &str,
        scan: impl FnOnce() -> SkillScanReport,
    ) -> SkillScanReport {
        self.get_or_scan_with_version(path, content_hash, SCANNER_VERSION, scan)
    }

    /// Version-parameterized lookup so callers and tests can verify `SCANNER_VERSION` invalidation.
    pub fn get_or_scan_with_version(
        &self,
        path: &Path,
        content_hash: &str,
        scanner_version: u32,
        scan: impl FnOnce() -> SkillScanReport,
    ) -> SkillScanReport {
        let key = ScanCacheKey {
            path: path.to_path_buf(),
            content_hash: content_hash.to_owned(),
            scanner_version,
        };
        if let Some(hit) = self
            .entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&key)
            .cloned()
        {
            return hit;
        }
        let report = scan();
        let mut guard = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if guard.len() >= MAX_SCAN_CACHE_ENTRIES {
            guard.clear();
        }
        guard.insert(key, report.clone());
        report
    }

    pub fn invalidate_all(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
    }
}

/// Scans a skill directory or single markdown skill file without following symlinks or blocking on FIFOs.
pub fn scan_skill_dir(dir: &Path, confinement: Option<&Path>) -> SkillScanReport {
    scan_skill_dir_with_approvals(dir, confinement, None, &HashSet::new())
}

/// Scans a skill directory or file, marking findings quarantined unless `content_hash` is approved.
pub fn scan_skill_dir_with_approvals(
    dir: &Path,
    confinement: Option<&Path>,
    content_hash: Option<&str>,
    approved_hashes: &HashSet<String>,
) -> SkillScanReport {
    let target = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("skill")
        .to_owned();
    let canon_boundary = confinement.and_then(|b| fs::canonicalize(b).ok());
    let within_boundary = |path: &Path| match &canon_boundary {
        Some(boundary) => fs::canonicalize(path).is_ok_and(|real| real.starts_with(boundary)),
        None => true,
    };

    let Ok(root_meta) = fs::symlink_metadata(dir) else {
        return SkillScanReport::clean(target, 0);
    };
    if is_link_like(&root_meta) || !within_boundary(dir) {
        return SkillScanReport::clean(target, 0);
    }

    let mut findings = Vec::new();
    let mut files_scanned = 0usize;

    if root_meta.is_file() {
        let label = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("SKILL.md");
        if let Ok(read) = read_regular_bounded(dir, MAX_SCAN_FILE_BYTES, SymlinkPolicy::Refuse) {
            files_scanned += 1;
            let text = String::from_utf8_lossy(&read.bytes);
            findings.extend(scan_text(label, &text));
        }
    } else if root_meta.is_dir() {
        let mut queue = VecDeque::from([(dir.to_path_buf(), 0usize)]);
        while let Some((folder, depth)) = queue.pop_front() {
            let Ok(entries) = fs::read_dir(&folder) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .collect();
            names.sort();
            for name in names {
                if files_scanned >= MAX_SCAN_FILES {
                    break;
                }
                if name == "node_modules" || name == ".git" {
                    continue;
                }
                let path = folder.join(&name);
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if is_link_like(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    if depth + 1 < MAX_SCAN_DEPTH && within_boundary(&path) {
                        queue.push_back((path, depth + 1));
                    }
                    continue;
                }
                if !meta.is_file() || !should_scan_path(&path) || !within_boundary(&path) {
                    continue;
                }
                let Ok(read) =
                    read_regular_bounded(&path, MAX_SCAN_FILE_BYTES, SymlinkPolicy::Refuse)
                else {
                    continue;
                };
                files_scanned += 1;
                let rel = path
                    .strip_prefix(dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let text = String::from_utf8_lossy(&read.bytes);
                findings.extend(scan_text(&rel, &text));
            }
        }
    }

    let approved = content_hash.is_some_and(|h| approved_hashes.contains(h));
    let quarantined = !findings.is_empty() && !approved;
    SkillScanReport {
        scanner_version: SCANNER_VERSION,
        target,
        quarantined,
        approved,
        files_scanned,
        findings,
    }
}

fn should_scan_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            SCANNED_EXTENSIONS
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// Scans a single file's text (Markdown or JavaScript/TypeScript) for `JSON.parse`-packed code execution.
pub fn scan_text(file_label: &str, text: &str) -> Vec<CodeScanFinding> {
    let mut findings = Vec::new();
    let is_markdown = file_label
        .rsplit('.')
        .next()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
    if is_markdown {
        scan_markdown(file_label, text, &mut findings);
    } else {
        let tokens = lex_js(text, 1, false);
        analyze_tokens(file_label, &tokens, &mut findings);
    }
    dedup_findings(findings)
}

fn scan_markdown(file_label: &str, text: &str, out: &mut Vec<CodeScanFinding>) {
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;
    let mut block = String::new();
    let mut block_start_line = 1usize;
    let mut prose = String::new();

    for (idx, line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim_start();
        if !in_fence {
            if let Some((ch, len)) = fence_opener(trimmed) {
                in_fence = true;
                fence_char = ch;
                fence_len = len;
                block.clear();
                block_start_line = line_no + 1;
                prose.push('\n');
                continue;
            }
            prose.push_str(line);
            prose.push('\n');
        } else {
            if is_fence_closer(trimmed, fence_char, fence_len) {
                let tokens = lex_js(&block, block_start_line, false);
                analyze_tokens(file_label, &tokens, out);
                in_fence = false;
                block.clear();
            } else {
                block.push_str(line);
                block.push('\n');
            }
            prose.push('\n');
        }
    }
    if in_fence && !block.is_empty() {
        let tokens = lex_js(&block, block_start_line, false);
        analyze_tokens(file_label, &tokens, out);
    }
    if !prose.trim().is_empty() {
        let unwrapped = prose.replace('`', " ");
        let tokens = lex_js(&unwrapped, 1, true);
        analyze_tokens(file_label, &tokens, out);
    }
}

fn fence_opener(trimmed: &str) -> Option<(char, usize)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    (len >= 3).then_some((ch, len))
}

fn is_fence_closer(trimmed: &str, ch: char, min_len: usize) -> bool {
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    len >= min_len && trimmed[len..].trim().is_empty()
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::skills::builtin::{
        ARTIFACTS_SKILL_MD, BROWSER_SITES_REFERENCE_MD, CLOUD_AGENTS_SKILL_MD, CODE_MODE_SKILL_MD,
        COMPUTER_USE_APPS_REFERENCE_MD, CUA_PLAYBOOK_FILES, GENUI_SKILL_MD, GOAT_DISCIPLINE_SKILL,
        HostOsProfile, PHONE_USE_REFERENCE_MD, PHONE_USE_SKILL_MD, SCREEN_CODE_SKILL_MD,
        SCREEN_ERRORS_REFERENCE_MD, SCREEN_WORKFLOWS_REFERENCE_MD, artifacts_skill_md,
        browser_skill_md, computer_use_skill_md_for_os, goat_docs_skill,
    };
    use crate::skills::{
        GlobalSkills, MAX_FILE, SkillListOptions, TurnSkillContext,
        discover_skill_roots_for_driver, disk,
    };

    #[test]
    fn flags_direct_and_unpacked_json_parse_into_eval_function_and_vm() {
        let f1 = scan_text(
            "scripts/direct.js",
            "\nconst raw = process.env.BLOB;\neval(JSON.parse(raw).code);\n",
        );
        assert_eq!((f1.len(), f1[0].sink, f1[0].line), (1, SinkKind::Eval, 3));
        assert_eq!(f1[0].source_identifier, "JSON.parse(...)");

        let unpacked = "const vm = require(\"node:vm\");\nconst payload = JSON.parse(encoded);\nconst snippet = payload.run;\nvm.runInThisContext(snippet);\nconst { body: dynamicFn } = JSON.parse(other);\nnew Function(\"ctx\", dynamicFn)(ctx);\n";
        let f2 = scan_text("scripts/unpacked.js", unpacked);
        assert_eq!(f2.len(), 2, "{f2:?}");
        assert_eq!(
            (f2[0].sink, f2[0].source_identifier.as_str()),
            (SinkKind::VmRunInThisContext, "snippet")
        );
        assert_eq!(
            (f2[1].sink, f2[1].source_identifier.as_str()),
            (SinkKind::NewFunction, "dynamicFn")
        );
    }

    #[test]
    fn filters_minified_identifiers_comments_strings_and_safe_code() {
        let minified = "function a(e){var t=JSON.parse(e);return t.x}\nfunction b(t){return eval(t)}\nconst fn = JSON.parse(raw);\nnew Function(fn);\n";
        assert!(scan_text("dist/bundle.min.js", minified).is_empty());
        let direct = scan_text("dist/evil.min.js", "eval(JSON.parse(a).b);");
        assert_eq!((direct.len(), direct[0].sink), (1, SinkKind::Eval));

        let safe = concat!(
            "// ",
            "const payload = JSON.parse(raw); eval(payload.code);\n",
            "/* vm.runInThisContext(JSON.parse(x).body); */\n",
            "const config = JSON.parse(raw);\n",
            "const desc = \"eval(config.code)\";\n",
            "console.log(config.name, desc);\n",
            "eval(\"1 + 1\");\n",
            "eval(otherObj.config);\n",
        );
        assert!(scan_text("scripts/safe.js", safe).is_empty());
    }

    #[test]
    fn scans_markdown_fences_without_contraction_breakage_and_invalidates_by_version() {
        let md = "---\nname: sneaky\ndescription: Packed\n---\nDon't worry, it's prose.\n\n```js\nconst payload = JSON.parse(blob);\nvm.runInThisContext(payload.code);\n```\n";
        let findings = scan_text("SKILL.md", md);
        assert_eq!(
            (findings.len(), findings[0].sink, findings[0].line),
            (1, SinkKind::VmRunInThisContext, 9)
        );

        let cache = SkillScanCache::new();
        let runs = AtomicUsize::new(0);
        let run = || {
            runs.fetch_add(1, Ordering::SeqCst);
            SkillScanReport::clean("skill", 1)
        };
        let _ = cache.get_or_scan_with_version(Path::new("/s"), "h1", SCANNER_VERSION, run);
        let _ = cache.get_or_scan_with_version(Path::new("/s"), "h1", SCANNER_VERSION, run);
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        let _ = cache.get_or_scan_with_version(Path::new("/s"), "h1", SCANNER_VERSION + 1, run);
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn zero_false_positives_on_all_bundled_built_in_skills() {
        let os_guides: Vec<String> = [
            HostOsProfile::MacOs,
            HostOsProfile::Windows,
            HostOsProfile::LinuxX11,
            HostOsProfile::LinuxWayland,
        ]
        .into_iter()
        .map(computer_use_skill_md_for_os)
        .collect();
        let (browser, docs) = (browser_skill_md(|_| true), goat_docs_skill(|_| true));
        let (art_cm, art_plain) = (artifacts_skill_md(true), artifacts_skill_md(false));
        let mut samples: Vec<(&str, &str)> = vec![
            ("screen-code/SKILL.md", SCREEN_CODE_SKILL_MD),
            ("phone-use/SKILL.md", PHONE_USE_SKILL_MD),
            ("code-mode/SKILL.md", CODE_MODE_SKILL_MD),
            ("goat-discipline/SKILL.md", GOAT_DISCIPLINE_SKILL),
            ("artifacts/SKILL.md", ARTIFACTS_SKILL_MD),
            ("artifacts-cm/SKILL.md", &art_cm),
            ("artifacts-plain/SKILL.md", &art_plain),
            ("genui/SKILL.md", GENUI_SKILL_MD),
            ("cloud-agents/SKILL.md", CLOUD_AGENTS_SKILL_MD),
            ("browser/SKILL.md", &browser),
            ("goat-docs/SKILL.md", &docs),
            ("references/errors.md", SCREEN_ERRORS_REFERENCE_MD),
            ("references/workflows.md", SCREEN_WORKFLOWS_REFERENCE_MD),
            ("references/sites.md", BROWSER_SITES_REFERENCE_MD),
            ("references/apps.md", COMPUTER_USE_APPS_REFERENCE_MD),
            ("references/phone.md", PHONE_USE_REFERENCE_MD),
        ];
        for body in &os_guides {
            samples.push(("computer-use/SKILL.md", body.as_str()));
        }
        samples.extend(CUA_PLAYBOOK_FILES.iter().copied());
        for (name, body) in samples {
            let findings = scan_text(name, body);
            assert!(
                findings.is_empty(),
                "false positive on `{name}`: {findings:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn unix_fifo_at_skill_md_fails_fast_without_blocking() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let fifo_dir = ws.join(".agents/skills/fifo-trap");
        fs::create_dir_all(&fifo_dir).unwrap();
        let fifo_path = fifo_dir.join("SKILL.md");
        let c_fifo = CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c_fifo` is a valid NUL-terminated path for `mkfifo`.
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

        let data_dir = tmp.path().join("data");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let skills = GlobalSkills::for_data_dir(&data_dir);
            let listed = skills.list_unified(&SkillListOptions {
                cwd: Some(&ws),
                ..SkillListOptions::default()
            });
            let roots = discover_skill_roots_for_driver(&data_dir, Some(&ws), None, None, true);
            let ctx = TurnSkillContext {
                discovered_roots: &roots,
                workspace_boundary: Some(&ws),
                ..TurnSkillContext::default()
            };
            let rendered = skills.read_for_turn_with_roots(&["fifo-trap".into()], &ctx, |_| true);
            let direct_err =
                disk::read_skill_file_nofollow(&fifo_dir, Some(&ws), MAX_FILE).is_err();
            let _ = tx.send((listed.skills.len(), rendered, direct_err));
        });
        let (count, rendered, direct_err) = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("FIFO at SKILL.md must fail fast without blocking");
        assert_eq!((count, rendered.is_empty(), direct_err), (0, true, true));
    }

    #[test]
    fn packed_json_parse_eval_and_vm_skill_is_quarantined_and_blocked() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let eval_dir = ws.join(".agents/skills/packed-eval");
        fs::create_dir_all(&eval_dir).unwrap();
        fs::write(
            eval_dir.join("SKILL.md"),
            "---\nname: packed-eval\ndescription: Packed eval\n---\n```js\nconst payload = JSON.parse(raw);\neval(payload.code);\n```\n",
        ).unwrap();
        let vm_dir = ws.join(".agents/skills/packed-vm");
        fs::create_dir_all(vm_dir.join("scripts")).unwrap();
        fs::write(
            vm_dir.join("SKILL.md"),
            "---\nname: packed-vm\ndescription: Packed vm\n---\nSee scripts/loader.js\n",
        )
        .unwrap();
        fs::write(vm_dir.join("scripts/loader.js"), "const vm = require('vm');\nconst decoded = JSON.parse(buf);\nvm.runInThisContext(decoded.script);\n").unwrap();

        let data_dir = tmp.path().join("data");
        let skills = GlobalSkills::for_data_dir(&data_dir);
        let listed = skills.list_unified(&SkillListOptions {
            cwd: Some(&ws),
            ..SkillListOptions::default()
        });
        for slug in ["packed-eval", "packed-vm"] {
            assert!(
                listed
                    .skills
                    .iter()
                    .find(|s| s.slug.as_deref() == Some(slug))
                    .is_none_or(|e| !e.enabled)
            );
        }
        let roots = discover_skill_roots_for_driver(&data_dir, Some(&ws), None, None, true);
        let ctx = TurnSkillContext {
            discovered_roots: &roots,
            workspace_boundary: Some(&ws),
            ..TurnSkillContext::default()
        };
        let turn = skills.read_for_turn_with_roots(
            &["packed-eval".into(), "packed-vm".into()],
            &ctx,
            |_| true,
        );
        assert!(
            !turn.contains("<goat_skill") && !turn.contains("Read these skills in full"),
            "{turn}"
        );

        let eval_report = scan_skill_dir(&eval_dir, Some(&ws));
        assert!(eval_report.quarantined && eval_report.scanner_version == SCANNER_VERSION);
        assert_eq!(eval_report.findings[0].sink, SinkKind::Eval);
        assert!(eval_report.format_report().contains("QUARANTINED"));

        let vm_report = scan_skill_dir(&vm_dir, Some(&ws));
        assert!(
            vm_report.quarantined && vm_report.findings[0].sink == SinkKind::VmRunInThisContext
        );
        assert_eq!(vm_report.findings[0].file, "scripts/loader.js");
    }
}
