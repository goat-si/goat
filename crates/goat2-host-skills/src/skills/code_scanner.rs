//! Deterministic static scanner for imported/untrusted skills and plugins.
//! Detects `JSON.parse(...)`-unpacked fields flowing into dynamic code execution sinks
//! (`eval`, `new Function`, `vm.runInThisContext`, `vm.runInNewContext`, `vm.runInContext`,
//! `new vm.Script`) while filtering noisy 1-2 character minified identifiers.

mod analyze;
mod lexer;

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_host_kit::regular_file::{SymlinkPolicy, is_link_like, read_regular_bounded};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use self::analyze::{analyze_tokens, dedup_findings};
use self::lexer::lex_js;

/// Bump whenever detection rules change to invalidate cached skill scan results.
pub const SCANNER_VERSION: u32 = 1;

pub(super) const RULE_JSON_PARSE_PACKED_CODE: &str = "json_parse_packed_code";
const RULE_SCANNER_INCOMPLETE: &str = "scanner_budget_exceeded";
/// Minimum identifier length tracked across statements (filters 1-2 char minified names).
pub(super) const MIN_TRACKED_IDENT_LEN: usize = 3;
const MAX_SCAN_FILES: usize = 64;
const MAX_SCAN_DEPTH: usize = 4;
const MAX_SCAN_FILE_BYTES: usize = 256 * 1024;
const MAX_SCAN_CACHE_ENTRIES: usize = 512;
const MAX_FINDINGS_PER_REPORT: usize = 32;
const MAX_FORMATTED_FINDINGS: usize = 12;

const SCANNED_EXTENSIONS: &[&str] = &["md", "js", "mjs", "cjs", "ts", "mts", "cts", "jsx", "tsx"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SinkKind {
    Eval,
    NewFunction,
    VmRunInThisContext,
    VmRunInNewContext,
    VmRunInContext,
    VmScript,
    ScannerLimit,
}

impl SinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Eval => "eval",
            Self::NewFunction => "new Function",
            Self::VmRunInThisContext => "vm.runInThisContext",
            Self::VmRunInNewContext => "vm.runInNewContext",
            Self::VmRunInContext => "vm.runInContext",
            Self::VmScript => "new vm.Script",
            Self::ScannerLimit => "scanner_limit",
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
    /// Whole-skill SHA-256 prefix covering every scanned file's relative path and raw bytes.
    pub tree_hash: String,
    pub quarantined: bool,
    pub approved: bool,
    pub incomplete: bool,
    pub files_scanned: usize,
    pub findings: Vec<CodeScanFinding>,
}

impl SkillScanReport {
    pub fn clean(target: impl Into<String>, files_scanned: usize) -> Self {
        Self {
            scanner_version: SCANNER_VERSION,
            target: target.into(),
            tree_hash: String::new(),
            quarantined: false,
            approved: false,
            incomplete: false,
            files_scanned,
            findings: Vec::new(),
        }
    }

    pub fn is_clean(&self) -> bool {
        self.findings.is_empty() && !self.incomplete
    }

    /// Formats a deterministic, human-readable summary of the scan outcome.
    pub fn format_report(&self) -> String {
        if self.findings.is_empty() {
            let note = if self.incomplete { " (incomplete)" } else { "" };
            return format!(
                "skill scan v{} clean{note}: {} ({} file(s) scanned)",
                self.scanner_version, self.target, self.files_scanned
            );
        }
        let status = if self.quarantined {
            "QUARANTINED"
        } else {
            "APPROVED"
        };
        let mut lines = vec![format!(
            "skill scan v{} {}: {} ({} finding(s) across {} file(s), hash={})",
            self.scanner_version,
            status,
            self.target,
            self.findings.len(),
            self.files_scanned,
            self.tree_hash
        )];
        for finding in self.findings.iter().take(MAX_FORMATTED_FINDINGS) {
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
        if self.findings.len() > MAX_FORMATTED_FINDINGS {
            lines.push(format!(
                "  ... and {} more finding(s)",
                self.findings.len() - MAX_FORMATTED_FINDINGS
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

/// Scans a skill directory or single markdown skill file without blocking on FIFOs.
/// Follows a symlinked skill root folder (matching `disk.rs` loader semantics) after verifying
/// confinement, while refusing symlinks and special files for every file inside.
pub fn scan_skill_dir(dir: &Path, confinement: Option<&Path>) -> SkillScanReport {
    scan_skill_dir_with_approvals(dir, confinement, &HashSet::new())
}

/// Scans a skill directory or file, marking findings quarantined unless the whole-skill
/// `tree_hash` is explicitly present in `approved_hashes`.
pub fn scan_skill_dir_with_approvals(
    dir: &Path,
    confinement: Option<&Path>,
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

    let Ok(link_meta) = fs::symlink_metadata(dir) else {
        return SkillScanReport::clean(target, 0);
    };
    let Ok(real_dir) = fs::canonicalize(dir) else {
        return SkillScanReport::clean(target, 0);
    };
    if !within_boundary(&real_dir) {
        return SkillScanReport::clean(target, 0);
    }

    let mut findings = Vec::new();
    let mut files_scanned = 0usize;
    let mut coverage_truncated = false;
    let mut budget_exhausted = false;
    let mut hasher = Sha256::new();

    if real_dir.is_file() {
        // Single-file skills may not be final symlinks.
        if is_link_like(&link_meta) {
            return SkillScanReport::clean(target, 0);
        }
        let label = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("SKILL.md");
        if let Ok(read) =
            read_regular_bounded(&real_dir, MAX_SCAN_FILE_BYTES, SymlinkPolicy::Refuse)
        {
            files_scanned += 1;
            coverage_truncated |= read.truncated;
            update_tree_hash(&mut hasher, label, &read.bytes);
            let text = String::from_utf8_lossy(&read.bytes);
            let (found, exhausted) = scan_text_detailed(label, &text);
            budget_exhausted |= exhausted;
            findings.extend(found);
        }
    } else if real_dir.is_dir() {
        let mut queue = VecDeque::from([(real_dir.clone(), 0usize)]);
        while let Some((folder, depth)) = queue.pop_front() {
            let Ok(entries) = fs::read_dir(&folder) else {
                coverage_truncated = true;
                continue;
            };
            let mut names: Vec<String> = entries
                .filter_map(|e| e.ok()?.file_name().into_string().ok())
                .collect();
            names.sort();
            for name in names {
                if files_scanned >= MAX_SCAN_FILES {
                    coverage_truncated = true;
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
                    if depth + 1 < MAX_SCAN_DEPTH {
                        if within_boundary(&path) {
                            queue.push_back((path, depth + 1));
                        }
                    } else {
                        coverage_truncated = true;
                    }
                    continue;
                }
                if !meta.is_file() || !should_scan_path(&path) || !within_boundary(&path) {
                    continue;
                }
                let Ok(read) =
                    read_regular_bounded(&path, MAX_SCAN_FILE_BYTES, SymlinkPolicy::Refuse)
                else {
                    coverage_truncated = true;
                    continue;
                };
                files_scanned += 1;
                coverage_truncated |= read.truncated;
                let rel = path
                    .strip_prefix(&real_dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                update_tree_hash(&mut hasher, &rel, &read.bytes);
                let text = String::from_utf8_lossy(&read.bytes);
                let (found, exhausted) = scan_text_detailed(&rel, &text);
                budget_exhausted |= exhausted;
                findings.extend(found);
            }
        }
    }

    let digest = format!("{:x}", hasher.finalize());
    let tree_hash = digest[..16].to_owned();
    let mut incomplete = coverage_truncated || budget_exhausted;
    if budget_exhausted && findings.is_empty() {
        findings.push(CodeScanFinding {
            rule_id: RULE_SCANNER_INCOMPLETE.to_owned(),
            severity: FindingSeverity::High,
            sink: SinkKind::ScannerLimit,
            source_identifier: "scan_budget".to_owned(),
            sink_expression: target.clone(),
            file: target.clone(),
            line: 1,
            message:
                "static scan hit safety budget or nesting limit; failing closed until reviewed"
                    .to_owned(),
        });
    }
    if findings.len() > MAX_FINDINGS_PER_REPORT {
        findings.truncate(MAX_FINDINGS_PER_REPORT);
        incomplete = true;
    }
    let approved = !tree_hash.is_empty() && approved_hashes.contains(&tree_hash);
    let quarantined = (!findings.is_empty() || budget_exhausted) && !approved;
    SkillScanReport {
        scanner_version: SCANNER_VERSION,
        target,
        tree_hash,
        quarantined,
        approved,
        incomplete,
        files_scanned,
        findings,
    }
}

fn update_tree_hash(hasher: &mut Sha256, rel: &str, bytes: &[u8]) {
    hasher.update((rel.len() as u64).to_le_bytes());
    hasher.update(rel.as_bytes());
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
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
    scan_text_detailed(file_label, text).0
}

fn scan_text_detailed(file_label: &str, text: &str) -> (Vec<CodeScanFinding>, bool) {
    let mut findings = Vec::new();
    let is_markdown = file_label
        .rsplit('.')
        .next()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
    let incomplete = if is_markdown {
        scan_markdown(file_label, text, &mut findings)
    } else {
        let lexed = lex_js(text, 1, false);
        let analyzed_incomplete = analyze_tokens(file_label, &lexed.tokens, &mut findings);
        lexed.incomplete || analyzed_incomplete
    };
    (dedup_findings(findings), incomplete)
}

fn scan_markdown(file_label: &str, text: &str, out: &mut Vec<CodeScanFinding>) -> bool {
    let mut in_fence = false;
    let mut fence_char = '`';
    let mut fence_len = 0usize;
    let mut block = String::new();
    let mut block_start_line = 1usize;
    let mut prose = String::new();
    let mut incomplete = false;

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
                let lexed = lex_js(&block, block_start_line, false);
                incomplete |= lexed.incomplete;
                incomplete |= analyze_tokens(file_label, &lexed.tokens, out);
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
        let lexed = lex_js(&block, block_start_line, false);
        incomplete |= lexed.incomplete;
        incomplete |= analyze_tokens(file_label, &lexed.tokens, out);
    }
    if !prose.trim().is_empty() {
        let unwrapped = prose.replace('`', " ");
        let lexed = lex_js(&unwrapped, 1, true);
        incomplete |= lexed.incomplete;
        incomplete |= analyze_tokens(file_label, &lexed.tokens, out);
    }
    incomplete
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
        GlobalSkills, SkillListOptions, TurnSkillContext, discover_skill_roots_for_driver,
    };

    #[test]
    fn flags_direct_and_unpacked_json_parse_into_eval_function_and_vm() {
        let f1 = scan_text(
            "scripts/direct.js",
            "\nconst raw = process.env.BLOB;\neval(JSON.parse(raw).code);\n",
        );
        assert_eq!((f1.len(), f1[0].sink, f1[0].line), (1, SinkKind::Eval, 3));
        assert_eq!(f1[0].source_identifier, "JSON.parse(...)");

        let unpacked = "import nodeVm from 'node:vm'\nconst payload = JSON.parse(encoded);\nconst snippet = payload.run;\nnodeVm.runInThisContext(snippet);\nconst { body: dynamicFn } = JSON.parse(other);\nnew Function(\"ctx\", dynamicFn)(ctx);\nnew nodeVm.Script(snippet);\n";
        let f2 = scan_text("scripts/unpacked.js", unpacked);
        assert_eq!(f2.len(), 3, "{f2:?}");
        assert_eq!(
            (f2[0].sink, f2[0].source_identifier.as_str()),
            (SinkKind::VmRunInThisContext, "snippet")
        );
        assert_eq!(
            (f2[1].sink, f2[1].source_identifier.as_str()),
            (SinkKind::NewFunction, "dynamicFn")
        );
        assert_eq!(f2[2].sink, SinkKind::VmScript);
    }

    #[test]
    fn filters_minified_identifiers_comments_strings_and_handles_adversarial_inputs() {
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

        // Regression: nested template recursion, unterminated multibyte comments, and many parens.
        let deep = "`${".repeat(4_000);
        let (_, incomplete) = scan_text_detailed("scripts/deep.js", &deep);
        assert!(
            incomplete,
            "excessive template nesting must mark incomplete"
        );
        assert!(scan_text("scripts/utf8.js", "/*é").is_empty());
        assert!(scan_text("scripts/utf8-kr.js", "/*한").is_empty());
        let many_parens = "(".repeat(20_000);
        assert!(scan_text("scripts/parens.js", &many_parens).is_empty());
        let repeated_regex = "/[".repeat(20_000);
        assert!(scan_text("scripts/re-bomb.js", &repeated_regex).is_empty());
        let chained_assign = "a=".repeat(20_000);
        assert!(scan_text("scripts/assign-bomb.js", &chained_assign).is_empty());
        let nested_arr = format!("{}{}", "const [".repeat(1_200), "]=0".repeat(1_200));
        assert!(scan_text_detailed("scripts/arr-bomb.js", &nested_arr).1);
        let nested_obj = format!("{}{}", "const {".repeat(1_200), "}=0".repeat(1_200));
        assert!(scan_text_detailed("scripts/obj-bomb.js", &nested_obj).1);
        let huge_id = "x".repeat(4_096);
        let names = (0..2_000)
            .map(|n| format!("v{n:04}"))
            .collect::<Vec<_>>()
            .join(",");
        let mem_probe = format!(
            "const {huge_id} = JSON.parse(raw);\nconst [{names}] = {huge_id};\neval({huge_id});\n"
        );
        let huge_findings = scan_text("scripts/huge-id.js", &mem_probe);
        assert_eq!(huge_findings.len(), 1);
        assert!(huge_findings[0].source_identifier.len() <= 131);
        let regex_then_eval =
            "const re = /`/;\nconst payload = JSON.parse(raw);\neval(payload.code);\n";
        assert_eq!(scan_text("scripts/re.js", regex_then_eval).len(), 1);
    }

    #[test]
    fn coverage_limits_do_not_quarantine_benign_skills_while_budget_exhaustion_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let deep_skill = tmp.path().join("deep-benign");
        fs::create_dir_all(deep_skill.join("a/b/c/d/e")).unwrap();
        fs::write(
            deep_skill.join("SKILL.md"),
            "---\nname: deep-benign\n---\nSafe\n",
        )
        .unwrap();
        fs::write(deep_skill.join("a/b/c/d/e/extra.js"), "console.log(1);\n").unwrap();
        let benign = scan_skill_dir(&deep_skill, None);
        assert!(benign.incomplete && !benign.quarantined && benign.findings.is_empty());

        let bomb_skill = tmp.path().join("budget-bomb");
        fs::create_dir_all(&bomb_skill).unwrap();
        fs::write(bomb_skill.join("SKILL.md"), "---\nname: bomb\n---\n").unwrap();
        fs::write(
            bomb_skill.join("bomb.js"),
            format!("{}{}", "const [".repeat(1_200), "]=0".repeat(1_200)),
        )
        .unwrap();
        let blocked = scan_skill_dir(&bomb_skill, None);
        assert!(blocked.incomplete && blocked.quarantined);
        assert_eq!(blocked.findings[0].sink, SinkKind::ScannerLimit);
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
    fn unix_fifo_at_skill_md_fails_fast_and_symlinked_skill_folder_is_still_quarantined() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        use crate::skills::{MAX_FILE, disk};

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
        let (ws_c, data_c, fifo_dir_c) = (ws.clone(), data_dir.clone(), fifo_dir.clone());
        std::thread::spawn(move || {
            let skills = GlobalSkills::for_data_dir(&data_c);
            let listed = skills.list_unified(&SkillListOptions {
                cwd: Some(&ws_c),
                ..SkillListOptions::default()
            });
            let roots = discover_skill_roots_for_driver(&data_c, Some(&ws_c), None, None, true);
            let ctx = TurnSkillContext {
                discovered_roots: &roots,
                workspace_boundary: Some(&ws_c),
                ..TurnSkillContext::default()
            };
            let rendered = skills.read_for_turn_with_roots(&["fifo-trap".into()], &ctx, |_| true);
            let direct_err =
                disk::read_skill_file_nofollow(&fifo_dir_c, Some(&ws_c), MAX_FILE).is_err();
            let _ = tx.send((listed.skills.len(), rendered, direct_err));
        });
        let (count, rendered, direct_err) = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("FIFO at SKILL.md must fail fast without blocking");
        assert_eq!((count, rendered.is_empty(), direct_err), (0, true, true));

        // Symlinked skill folder inside global skills must still be scanned and quarantined.
        let external = tmp.path().join("external-evil");
        fs::create_dir_all(&external).unwrap();
        fs::write(
            external.join("SKILL.md"),
            "---\nname: linked-evil\n---\n```js\nconst payload = JSON.parse(raw);\neval(payload.code);\n```\n",
        )
        .unwrap();
        let skills = GlobalSkills::for_data_dir(&data_dir);
        fs::create_dir_all(skills.dir()).unwrap();
        std::os::unix::fs::symlink(&external, skills.dir().join("linked-evil")).unwrap();
        let report = scan_skill_dir(&skills.dir().join("linked-evil"), None);
        assert!(report.quarantined, "symlinked skill folder must be scanned");
        let turn = skills.read_for_turn(&["goat:linked-evil".into()], &[]);
        assert!(turn.contains("<goat_skill_quarantined") && !turn.contains("<goat_skill "));
    }

    #[test]
    fn packed_json_parse_eval_and_vm_skill_is_quarantined_and_tree_hash_invalidates_approval() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let eval_dir = ws.join(".agents/skills/packed-eval");
        fs::create_dir_all(&eval_dir).unwrap();
        fs::write(
            eval_dir.join("SKILL.md"),
            "---\nname: packed-eval\ndescription: Packed eval\n---\n```js\nconst payload = JSON.parse(raw);\neval(payload.code);\n```\n",
        )
        .unwrap();
        let vm_dir = ws.join(".agents/skills/packed-vm");
        fs::create_dir_all(vm_dir.join("scripts")).unwrap();
        fs::write(
            vm_dir.join("SKILL.md"),
            "---\nname: packed-vm\ndescription: Packed vm\n---\nSee scripts/loader.js\n",
        )
        .unwrap();
        fs::write(
            vm_dir.join("scripts/loader.js"),
            "const vm = require('vm');\nconst decoded = JSON.parse(buf);\nvm.runInThisContext(decoded.script);\n",
        )
        .unwrap();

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
            !turn.contains("<goat_skill ") && !turn.contains("Read these skills in full"),
            "{turn}"
        );
        assert!(turn.contains("<goat_skill_quarantined") && turn.contains("QUARANTINED"));

        let vm_report = skills.inspect_skill_security(&vm_dir, Some(&ws));
        assert!(
            vm_report.quarantined && vm_report.findings[0].sink == SinkKind::VmRunInThisContext
        );
        assert_eq!(vm_report.findings[0].file, "scripts/loader.js");

        // Approving the exact whole-tree hash allows execution; editing scripts/ re-quarantines.
        skills.approve_skill_tree_hash(vm_report.tree_hash.clone());
        let allowed = skills.read_for_turn_with_roots(&["packed-vm".into()], &ctx, |_| true);
        assert!(
            allowed.contains("<goat_skill name=\"packed-vm\""),
            "{allowed}"
        );

        fs::write(
            vm_dir.join("scripts/loader.js"),
            "const vm = require('vm');\nconst decoded = JSON.parse(buf);\nvm.runInThisContext(decoded.other);\n",
        )
        .unwrap();
        let reblocked = skills.read_for_turn_with_roots(&["packed-vm".into()], &ctx, |_| true);
        assert!(
            !reblocked.contains("<goat_skill ") && reblocked.contains("<goat_skill_quarantined"),
            "{reblocked}"
        );
    }
}
