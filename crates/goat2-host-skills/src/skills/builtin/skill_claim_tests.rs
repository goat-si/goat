//! Executable Builtin Skill Claim Drift Gate (`computer-use` + `phone-use`).
//!
//! Mechanically extracts every refusal/error/detail code, GOAT MCP tool / capability path,
//! screen-cell JS surface method (`screen.*`, `app.*`, `phone.*`, `tab.*`, `obs.*`), and
//! contract field identifier documented in the built-in `computer-use` (all 4 `HostOsProfile`
//! variants) and `phone-use` `SKILL.md` + core prompts, and verifies each one directly against
//! the real production Rust/JS contract sources and structured MCP catalog JSONs in the workspace.
//!
//! Test-only files (`*_tests.rs`, `tests.rs`, `/tests/`) and `#[cfg(test)]` blocks are stripped
//! before extraction so test literals or prose comments can never mask a missing production symbol.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::*;

#[derive(Debug, Default)]
struct WorkspaceTruth {
    /// Production string literals and Rust/JS contract identifiers (excluding tests & comments).
    prod_symbols: BTreeSet<String>,
    /// Structured MCP tool names and dotted capability paths from `registry.json` + `catalog/*.json`.
    mcp_tools: BTreeSet<String>,
    /// Methods exposed on each surface object in `crates/goat2-screen-cell/src/prelude.js`.
    prelude_methods: BTreeMap<String, BTreeSet<String>>,
    /// Keys `screen.phone({ ... })` accepts.
    phone_query_keys: BTreeSet<String>,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("goat2-host-skills lives at <repo>/crates/goat2-host-skills")
        .to_path_buf()
}

fn is_test_source_path(path: &Path) -> bool {
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if file_name == "tests.rs"
        || file_name.ends_with("_tests.rs")
        || file_name.ends_with("_test.rs")
        || file_name.contains("_tests_")
    {
        return true;
    }
    path.components()
        .any(|c| c.as_os_str() == "tests" || c.as_os_str() == "__tests__")
}

/// Strips `#[cfg(test)]` trailing test modules and `//` line comments from a Rust file so only
/// production code contributes to the truth set.
fn strip_rust_tests_and_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut in_cfg_test = false;
    let mut brace_depth: i32 = 0;
    let mut pending_cfg_test = false;

    for raw_line in src.lines() {
        let line = strip_line_comment_preserving_strings(raw_line);
        let trimmed = line.trim();

        if !in_cfg_test {
            if trimmed.starts_with("#[cfg(test)]")
                || trimmed.starts_with("#[cfg(all(test,")
                || trimmed.starts_with("#[cfg(any(test,")
            {
                pending_cfg_test = true;
                continue;
            }
            if pending_cfg_test {
                if trimmed.is_empty() || trimmed.starts_with("#[") {
                    continue;
                }
                if trimmed.ends_with(';') {
                    // Single-line item like `mod tests;`
                    pending_cfg_test = false;
                    continue;
                }
                let delta = count_braces(trimmed);
                if delta > 0 {
                    in_cfg_test = true;
                    brace_depth = delta;
                    pending_cfg_test = false;
                    continue;
                }
                if trimmed.contains('{') && delta == 0 {
                    // One-line `{ ... }` test item
                    pending_cfg_test = false;
                    continue;
                }
                // Multi-line signature before `{` (e.g. `fn foo(\n...) {`)
                continue;
            }
            out.push_str(&line);
            out.push('\n');
        } else {
            brace_depth += count_braces(trimmed);
            if brace_depth <= 0 {
                in_cfg_test = false;
                brace_depth = 0;
            }
        }
    }
    out
}

fn strip_line_comment_preserving_strings(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' && (in_double || in_single) {
            escaped = true;
            i += 1;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
        } else if b == b'\'' && !in_double {
            // Only treat `'...'` as string in JS; in Rust lifetimes use single quotes.
            in_single = !in_single;
        } else if b == b'/' && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return line[..i].to_owned();
        }
        i += 1;
    }
    line.to_owned()
}

fn count_braces(line: &str) -> i32 {
    let mut depth = 0i32;
    let mut in_double = false;
    let mut escaped = false;
    for b in line.bytes() {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' && in_double {
            escaped = true;
            continue;
        }
        if b == b'"' {
            in_double = !in_double;
            continue;
        }
        if !in_double {
            if b == b'{' {
                depth += 1;
            } else if b == b'}' {
                depth -= 1;
            }
        }
    }
    depth
}

fn snake_to_camel(snake: &str) -> String {
    let mut out = String::with_capacity(snake.len());
    let mut upper_next = false;
    for ch in snake.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.push(ch.to_ascii_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn collect_tokens_from_source(src: &str, is_rust: bool, out: &mut BTreeSet<String>) {
    let has_camel_serde = is_rust && src.contains("rename_all = \"camelCase\"");
    let has_snake_serde = is_rust && src.contains("rename_all = \"snake_case\"");

    // 1) Quoted string literals ("foo_bar", 'foo_bar')
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote == b'"' || (!is_rust && quote == b'\'') {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == quote {
                    break;
                }
                j += 1;
            }
            if j < bytes.len() {
                if let Ok(lit) = std::str::from_utf8(&bytes[start..j]) {
                    let trimmed = lit.trim();
                    if !trimmed.is_empty()
                        && trimmed.len() <= 96
                        && trimmed.bytes().all(is_ident_char)
                    {
                        out.insert(trimmed.to_owned());
                    }
                    // Also collect embedded identifier tokens inside structured JS/Rust keys
                    // (e.g. `"flagSecureWindow": true` or `abortReason: "taint_abort"`).
                    for token in trimmed
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
                    {
                        if token.len() >= 3
                            && (token.contains('_')
                                || token.chars().any(|c| c.is_ascii_uppercase()))
                        {
                            out.insert(token.to_owned());
                        }
                    }
                }
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }

    // 2) Bare Rust/JS identifiers (struct fields, JS object property keys, constants).
    for word in src.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
        if word.len() < 3 {
            continue;
        }
        out.insert(word.to_owned());
        if has_camel_serde && word.contains('_') {
            out.insert(snake_to_camel(word));
        }
        if has_snake_serde && word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            // PascalCase enum variant under `rename_all = "snake_case"` -> snake_case
            let mut snake = String::new();
            for (idx, ch) in word.chars().enumerate() {
                if ch.is_ascii_uppercase() {
                    if idx > 0 {
                        snake.push('_');
                    }
                    snake.push(ch.to_ascii_lowercase());
                } else {
                    snake.push(ch);
                }
            }
            out.insert(snake);
        }
    }
}

fn walk_dir_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_dir_files(&path, files);
        } else {
            files.push(path);
        }
    }
}

fn extract_mcp_catalog_tools(root: &Path, out: &mut BTreeSet<String>) {
    let catalog_dir = root.join("crates/goat2-host-mcp-catalog/src");

    // 1) registry.json (top-level array of tool paths or objects with path/name)
    let registry_path = catalog_dir.join("registry.json");
    if let Ok(raw) = fs::read_to_string(&registry_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(arr) = val.as_array()
    {
        for item in arr {
            if let Some(s) = item.as_str() {
                out.insert(s.to_owned());
            } else if let Some(obj) = item.as_object() {
                for key in ["path", "name"] {
                    if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
                        out.insert(s.to_owned());
                    }
                }
                let aliases = obj.get("aliases").and_then(|v| v.as_array());
                out.extend(
                    aliases
                        .into_iter()
                        .flatten()
                        .filter_map(|alias| alias.as_str().map(str::to_owned)),
                );
            }
        }
    }

    // 2) catalog/*.json (structured path / name / aliases ONLY — never guide or description prose)
    let mut json_files = Vec::new();
    walk_dir_files(&catalog_dir.join("catalog"), &mut json_files);
    for file in json_files {
        if file.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&file) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        if let Some(arr) = val.as_array() {
            for entry in arr {
                let Some(obj) = entry.as_object() else {
                    continue;
                };
                for key in ["path", "name"] {
                    if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
                        out.insert(s.to_owned());
                    }
                }
                if let Some(aliases) = obj.get("aliases").and_then(|v| v.as_array()) {
                    for alias in aliases {
                        if let Some(s) = alias.as_str() {
                            out.insert(s.to_owned());
                        }
                    }
                }
            }
        }
    }

    // 3) Top-level MCP wrapper tools exposed to agents (`goat_call`, `goat_screen_run`, `goat_run`,
    //    `goat_describe`) verified directly from `crates/goat2-host-mcp-catalog/src/lib.rs`.
    if let Ok(lib_rs) = fs::read_to_string(catalog_dir.join("lib.rs")) {
        for tool in ["goat_call", "goat_describe", "goat_run", "goat_screen_run"] {
            if lib_rs.contains(&format!("\"{tool}\"")) {
                out.insert(tool.to_owned());
            }
        }
    }
}

/// Extracts JS surface method names defined in `crates/goat2-screen-cell/src/prelude.js`.
fn extract_prelude_methods(root: &Path) -> BTreeMap<String, BTreeSet<String>> {
    let prelude_path = root.join("crates/goat2-screen-cell/src/prelude.js");
    let src =
        fs::read_to_string(&prelude_path).expect("read crates/goat2-screen-cell/src/prelude.js");
    let mut methods: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // Helper: extract object literal property names `  ident:` / `  async ident(` inside a section.
    fn extract_prop_names(section: &str) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        for raw_line in section.lines() {
            let line = strip_line_comment_preserving_strings(raw_line);
            let trimmed = line.trim();
            // Match `methodName: (` or `methodName: async (` or `methodName: function` or `async methodName(`
            if let Some((lhs, rhs)) = trimmed.split_once(':') {
                let key = lhs.trim();
                let rhs = rhs.trim();
                if !key.is_empty()
                    && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && (rhs.starts_with('(')
                        || rhs.starts_with("async ")
                        || rhs.starts_with("async(")
                        || rhs.starts_with("__")
                        || rhs.starts_with("function"))
                {
                    set.insert(key.to_owned());
                }
            }
        }
        set
    }

    // 1) `screen.*` from `const __screen = {` to `for (const key of Object.keys(__screen))`
    if let Some((_, rest)) = src.split_once("const __screen = {") {
        let section = rest
            .split("for (const key of Object.keys(__screen))")
            .next()
            .unwrap_or(rest);
        let mut screen_set = extract_prop_names(section);
        // Also capture low-level methods added via `...Object.fromEntries([ ... ].map(method =>`
        if let Some((_, arr_rest)) = section.split_once("Object.fromEntries([")
            && let Some((arr_body, _)) = arr_rest.split_once("].map(")
        {
            let mut rem = arr_body;
            while let Some((_, after_q)) = rem.split_once('\'') {
                let Some((name, after_end)) = after_q.split_once('\'') else {
                    break;
                };
                if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    screen_set.insert(name.to_owned());
                }
                rem = after_end;
            }
        }
        // Also capture inline shorthand properties like `values: __values, state: __guestState, cursor: __cursor`
        for prop in ["values", "state", "cursor", "debug"] {
            if section.contains(prop) {
                screen_set.insert(prop.to_owned());
            }
        }
        methods.insert("screen".into(), screen_set);
    }

    // 2) `screen.cursor.*` from `const __cursor =` (uses `obj.<method> = ...`)
    if let Some((_, rest)) = src.split_once("const __cursor =") {
        let section = rest
            .split("return Object.freeze(obj);")
            .next()
            .unwrap_or(rest);
        let mut cursor_set = extract_prop_names(section);
        for raw_line in section.lines() {
            let line = strip_line_comment_preserving_strings(raw_line);
            if let Some(after) = line.trim().strip_prefix("obj.")
                && let Some((name, _)) = after.split_once('=')
            {
                let name = name.trim();
                if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    cursor_set.insert(name.to_owned());
                }
            }
        }
        methods.insert("screen.cursor".into(), cursor_set);
    }

    // 3) `app.*` and `tab.*` from `const __target =` + `const __tabExtras =`
    let mut extra_methods = BTreeSet::new();
    if let Some((_, rest)) = src.split_once("const __tabExtras =") {
        let section = rest.split("\nconst __").next().unwrap_or(rest);
        extra_methods = extract_prop_names(section);
    }
    if let Some((_, rest)) = src.split_once("const __target =") {
        let section = rest.split("\nconst __phone =").next().unwrap_or(rest);
        let mut target_props = extract_prop_names(section);
        target_props.extend(extra_methods.iter().cloned());
        // Capture ES6 shorthand method exports inside `const common = { ... }` (e.g. `observe,`)
        if let Some((_, common_rest)) = section.split_once("const common = {")
            && let Some((common_body, _)) = common_rest.split_once("const surface =")
        {
            for raw_line in common_body.lines() {
                let line = strip_line_comment_preserving_strings(raw_line);
                let trimmed = line.trim();
                if let Some(ident) = trimmed.strip_suffix(',')
                    && !ident.is_empty()
                    && ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                {
                    target_props.insert(ident.to_owned());
                }
            }
        }
        methods.insert("app".into(), target_props.clone());
        methods.insert("tab".into(), target_props);
    }

    // 4) `phone.*` from `const __phone = (bound) => {`
    if let Some((_, rest)) = src.split_once("const __phone =") {
        let section = rest.split("\nconst __screen =").next().unwrap_or(rest);
        let mut phone_props = extract_prop_names(section);
        // `phone.fillSecret` / `phone.claimControl` etc. are defined directly on the returned object.
        if section.contains("claimControl:") {
            phone_props.insert("claimControl".into());
        }
        methods.insert("phone".into(), phone_props);
    }

    // 5) `obs.*` (`obs.ref`)
    let mut obs_props = BTreeSet::new();
    if src.contains("obs.ref(") || src.contains("ref: (") || src.contains("ref(") {
        obs_props.insert("ref".into());
    }
    methods.insert("obs".into(), obs_props);

    methods
}

/// Extracts the keys of the `__only('phone query', raw, [...])` check in `prelude.js`.
fn extract_phone_query_keys(root: &Path) -> BTreeSet<String> {
    let src = fs::read_to_string(root.join("crates/goat2-screen-cell/src/prelude.js"))
        .expect("read crates/goat2-screen-cell/src/prelude.js");
    src.split_once("__only('phone query', raw, [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(keys, _)| {
            keys.split(',')
                .map(|key| key.trim().trim_matches('\'').to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn load_workspace_truth() -> WorkspaceTruth {
    let root = workspace_root();
    let mut truth = WorkspaceTruth::default();

    let source_dirs = [
        "crates/goat2-host-cua/src",
        "crates/goat2-host-screen/src",
        "crates/goat2-phone/src",
        "crates/goat2-screen-cell/src",
        "crates/goat2-contracts/src",
        "crates/goat2-host-device/src",
        "crates/goat2-host-mcp-dispatch/src/core/mcp_ops",
        "vendor/cua-driver-contract/src",
    ];
    for rel in source_dirs {
        let mut files = Vec::new();
        walk_dir_files(&root.join(rel), &mut files);
        for file in files {
            if is_test_source_path(&file) {
                continue;
            }
            let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext != "rs" && ext != "js" {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&file) else {
                continue;
            };
            let cleaned = if ext == "rs" {
                strip_rust_tests_and_comments(&raw)
            } else {
                raw.lines()
                    .map(strip_line_comment_preserving_strings)
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            collect_tokens_from_source(&cleaned, ext == "rs", &mut truth.prod_symbols);
        }
    }

    extract_mcp_catalog_tools(&root, &mut truth.mcp_tools);
    truth.prelude_methods = extract_prelude_methods(&root);
    truth.phone_query_keys = extract_phone_query_keys(&root);
    truth
}

/// Extracts inline backticked spans (`...`) outside triple-backtick code blocks, plus code blocks.
fn extract_backtick_spans(md: &str) -> (Vec<String>, Vec<String>) {
    let mut inline_spans = Vec::new();
    let mut code_blocks = Vec::new();
    let mut in_fence = false;
    let mut current_block = String::new();

    for line in md.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_fence {
                code_blocks.push(std::mem::take(&mut current_block));
                in_fence = false;
            } else {
                in_fence = true;
            }
            continue;
        }
        if in_fence {
            current_block.push_str(line);
            current_block.push('\n');
            continue;
        }
        let mut rest = line;
        while let Some((_, after_open)) = rest.split_once('`') {
            let Some((span, after_close)) = after_open.split_once('`') else {
                break;
            };
            if !span.is_empty() {
                inline_spans.push(span.to_owned());
            }
            rest = after_close;
        }
    }
    (inline_spans, code_blocks)
}

/// Non-refusal snake_case identifiers that legitimately appear in skill prose (OS env vars,
/// external CLI flags, example placeholder values, UI keys, or platform names).
fn is_non_code_prose_snake_token(token: &str) -> bool {
    matches!(
        token,
        // Placeholder / example literals in prose or cheat-sheet examples
        "bundle_id"
            | "window_id"
            | "delivery_mode"
            | "cursor_before"
            | "cursor_after"
            | "volume_up"
            | "volume_down"
            | "ax_press"
            | "expected_observation_id"
            | "portrait_upside_down"
            // Skill / XML tag / OS / external tool identifiers
            | "computer_use"
            | "phone_use"
            | "goat_screen_run"
            | "goat_call"
            | "app_name"
            | "is_on_screen"
            | "z_index"
            | "on_current_space"
            | "window_count"
            // Detail token of the pinned external computer-use driver, not of a source in this repository
            | "dictation_active"
    )
}

/// Verifies all claims in a built-in skill markdown document against [`WorkspaceTruth`].
fn verify_skill_claims(
    skill_label: &str,
    markdown: &str,
    truth: &WorkspaceTruth,
) -> Result<(), Vec<String>> {
    let mut failures = Vec::new();
    let (inline_spans, code_blocks) = extract_backtick_spans(markdown);

    // 1) Verify every backticked standalone snake_case / kebab-case refusal/error/contract code.
    for span in &inline_spans {
        let trimmed = span.trim();
        // Skip paths, shell commands, objects, function calls, flags, versions, and bundle IDs.
        if trimmed.contains(' ')
            || trimmed.contains('(')
            || trimmed.contains('/')
            || trimmed.contains('{')
            || trimmed.contains('[')
            || trimmed.contains(':')
            || trimmed.contains('=')
            || trimmed.contains('<')
            || trimmed.contains('+')
            || trimmed.starts_with('-')
            || trimmed.starts_with('@')
        {
            continue;
        }

        // Dotted GOAT MCP capability paths (e.g. `device.open`, `computer_use.request`, `handoff.create`)
        if let Some((prefix, _suffix)) = trimmed.split_once('.') {
            if matches!(
                prefix,
                "device" | "computer_use" | "handoff" | "decision" | "memory" | "thread"
            ) && !truth.mcp_tools.contains(trimmed)
            {
                failures.push(format!(
                    "{skill_label}: MCP capability `{trimmed}` not found in structured MCP catalog"
                ));
            }
            continue;
        }

        // Top-level MCP tools (`goat_*`)
        if trimmed.starts_with("goat_") {
            if !truth.mcp_tools.contains(trimmed) {
                failures.push(format!(
                    "{skill_label}: top-level MCP tool `{trimmed}` not found in MCP catalog"
                ));
            }
            continue;
        }

        // Standalone lowercase snake_case error/refusal/detail codes (e.g. `window_not_key`,
        // `taint_abort`, `privacy_curtain_active`, `computer_denylist_refused`)
        if trimmed.contains('_')
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            && !is_non_code_prose_snake_token(trimmed)
            && !truth.prod_symbols.contains(trimmed)
        {
            failures.push(format!(
                "{skill_label}: snake_case code `{trimmed}` not found in production Rust/JS contract sources"
            ));
        }

        // Known kebab-case driver refusal codes (e.g. `linux-hyprland-plugin-abi`)
        if trimmed.starts_with("linux-") && !truth.prod_symbols.contains(trimmed) {
            failures.push(format!(
                "{skill_label}: kebab-case code `{trimmed}` not found in production Rust/JS contract sources"
            ));
        }
    }

    // 2) Verify every screen-cell JS API call (`screen.*(`, `screen.cursor.*(`, `app.*(`,
    //    `phone.*(`, `tab.*(`, `obs.*(`) across inline spans and fenced JS blocks.
    let all_code_snippets = inline_spans.iter().chain(code_blocks.iter());
    for snippet in all_code_snippets {
        // Strip single-line `//` comments inside JS cheat-sheet blocks before scanning calls.
        for raw_line in snippet.lines() {
            let line = strip_line_comment_preserving_strings(raw_line);
            for call in line.split("screen.phone({").skip(1) {
                let query = call.split('}').next().unwrap_or_default();
                for field in query.split(',') {
                    let key = field.split([':', '?']).next().unwrap_or_default().trim();
                    if !key.is_empty() && !truth.phone_query_keys.contains(key) {
                        failures.push(format!(
                            "{skill_label}: screen.phone() does not take `{key}`"
                        ));
                    }
                }
            }
            for (surface, prefix) in [
                ("screen.cursor", "screen.cursor."),
                ("screen", "screen."),
                ("app", "app."),
                ("phone", "phone."),
                ("tab", "tab."),
                ("obs", "obs."),
            ] {
                let mut cursor = line.as_str();
                while let Some(pos) = cursor.find(prefix) {
                    // Require word boundary before `prefix` so `my_app.foo(` doesn't match `app.`.
                    let prev_ok = pos == 0
                        || !cursor.as_bytes()[pos - 1].is_ascii_alphanumeric()
                            && cursor.as_bytes()[pos - 1] != b'_'
                            && cursor.as_bytes()[pos - 1] != b'.';
                    let after = &cursor[pos + prefix.len()..];
                    cursor = after;
                    if !prev_ok {
                        continue;
                    }
                    // Skip `screen.cursor.` when scanning `screen.`
                    if surface == "screen" && after.starts_with("cursor.") {
                        continue;
                    }
                    let ident: String = after
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if ident.is_empty() {
                        continue;
                    }
                    let rest = &after[ident.len()..];
                    if !rest.starts_with('(') {
                        continue;
                    }
                    let known = truth
                        .prelude_methods
                        .get(surface)
                        .is_some_and(|set| set.contains(&ident));
                    if !known {
                        failures.push(format!(
                            "{skill_label}: JS surface method `{surface}.{ident}()` not defined in prelude.js"
                        ));
                    }
                }
            }
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

#[test]
fn computer_use_skill_claims_match_production_codebase_across_all_os_profiles() {
    let truth = load_workspace_truth();
    assert!(
        !truth.prod_symbols.is_empty()
            && !truth.mcp_tools.is_empty()
            && truth.prelude_methods.contains_key("app")
            && truth.prelude_methods.contains_key("screen"),
        "workspace truth extraction must populate symbols, MCP catalog, and prelude methods"
    );

    let mut all_failures = Vec::new();
    for profile in HostOsProfile::ALL {
        let md = computer_use_skill_md_for_os(profile);
        let core = computer_use_skill_core(profile);
        if let Err(errs) =
            verify_skill_claims(&format!("computer-use({profile:?})/SKILL.md"), &md, &truth)
        {
            all_failures.extend(errs);
        }
        if let Err(errs) =
            verify_skill_claims(&format!("computer-use({profile:?})/core"), &core, &truth)
        {
            all_failures.extend(errs);
        }
    }

    // Verify key documented camelCase contract identifiers for computer-use exist in production sources.
    for ident in [
        "bundleId",
        "windowId",
        "nothingSent",
        "nextStep",
        "nextCall",
        "playbook",
        "throwOnRefusal",
        "interactiveOnly",
        "helpText",
        "imageRef",
        "remoteLiveAccess",
    ] {
        assert!(
            truth.prod_symbols.contains(ident),
            "computer-use contract identifier `{ident}` missing from production sources"
        );
    }

    assert!(
        all_failures.is_empty(),
        "computer-use skill claim drift detected:\n{}",
        all_failures.join("\n")
    );
}

#[test]
fn phone_use_skill_claims_match_production_codebase() {
    let truth = load_workspace_truth();
    assert!(
        truth.prelude_methods.contains_key("phone"),
        "prelude.js must define phone surface methods"
    );

    let mut all_failures = Vec::new();
    if let Err(errs) = verify_skill_claims("phone-use/SKILL.md", PHONE_USE_SKILL_MD, &truth) {
        all_failures.extend(errs);
    }
    if let Err(errs) = verify_skill_claims("phone-use/core", PHONE_USE_SKILL_CORE, &truth) {
        all_failures.extend(errs);
    }

    // Verify key documented camelCase contract identifiers for phone-use exist in production sources.
    for ident in [
        "abortReason",
        "privacyCurtainActive",
        "secureScreenDetected",
        "hasPasswordField",
        "maskedRegions",
        "imageIncluded",
        "flagSecureAllowedByHost",
        "flagSecureWindow",
        "screenshotsDropped",
        "droppedImageRefs",
        "screenshotHint",
        "elementlessPolls",
        "driverDiagnostics",
        "phoneSecureScreenCurtain",
        "keyChords",
        "durationMs",
        "timeoutMs",
        "stableMs",
    ] {
        assert!(
            truth.prod_symbols.contains(ident),
            "phone-use contract identifier `{ident}` missing from production sources"
        );
    }

    assert!(
        all_failures.is_empty(),
        "phone-use skill claim drift detected:\n{}",
        all_failures.join("\n")
    );
}

#[test]
fn screen_guides_and_every_reference_match_the_production_codebase() {
    let truth = load_workspace_truth();
    assert!(truth.phone_query_keys.contains("host"));
    let browser = browser_skill_md(|_| true);
    let mut documents = vec![
        ("screen-code/SKILL.md", SCREEN_CODE_SKILL_MD),
        ("browser/SKILL.md", browser.as_str()),
        ("references/errors.md", SCREEN_ERRORS_REFERENCE_MD),
        ("references/workflows.md", SCREEN_WORKFLOWS_REFERENCE_MD),
        ("references/sites.md", BROWSER_SITES_REFERENCE_MD),
        ("references/apps.md", COMPUTER_USE_APPS_REFERENCE_MD),
        ("references/phone.md", PHONE_USE_REFERENCE_MD),
    ];
    documents.extend(CUA_PLAYBOOK_FILES.iter().copied());
    let failures: Vec<String> = documents
        .into_iter()
        .filter_map(|(label, text)| verify_skill_claims(label, text, &truth).err())
        .flatten()
        .collect();
    assert!(
        failures.is_empty(),
        "screen guide or reference claim drift detected:\n{}",
        failures.join("\n")
    );
}

#[test]
fn skill_claim_drift_gate_rejects_drifted_codes_tools_and_methods() {
    let truth = load_workspace_truth();
    let drifted_doc = r#"
---
name: synthetic-drift
---
- Refusal `totally_bogus_refusal_code` and `linux-bogus-plugin-abi`.
- Call `device.nonexistent_rpc` or `goat_nonexistent_tool`.
```js
await app.nonexistentDesktopMethod();
await phone.phantomPhoneGesture();
await screen.phone({ deviceId, phantomKey: 2 });
await screen.bogusSurface();
```
"#;
    let errs = verify_skill_claims("synthetic-drift", drifted_doc, &truth)
        .expect_err("drift gate MUST fail on bogus refusal codes, tools, and methods");
    let joined = errs.join("\n");
    for expected in [
        "totally_bogus_refusal_code",
        "linux-bogus-plugin-abi",
        "device.nonexistent_rpc",
        "goat_nonexistent_tool",
        "app.nonexistentDesktopMethod()",
        "phone.phantomPhoneGesture()",
        "screen.phone() does not take `phantomKey`",
        "screen.bogusSurface()",
    ] {
        assert!(
            joined.contains(expected),
            "drift gate missed `{expected}`; got:\n{joined}"
        );
    }
}
