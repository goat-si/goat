//! Keeps the published `screen.phone()` contract equal to the code: the method and option names of
//! `prelude.js` against every list an agent reads, and the refusal codes of the phone path against
//! `references/errors.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::*;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the crate lives at <repo>/crates/goat2-host-skills")
        .to_path_buf()
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// The text between `start` and the next `end`.
fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let (_, rest) = text
        .split_once(start)
        .unwrap_or_else(|| panic!("missing `{start}`"));
    rest.split_once(end)
        .unwrap_or_else(|| panic!("no `{end}` after `{start}`"))
        .0
}

fn ident(text: &str) -> &str {
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(text.len());
    &text[..end]
}

/// Every string literal quoted with `quote` in `text`.
fn literals(text: &str, quote: char) -> Vec<&str> {
    text.split(quote).skip(1).step_by(2).collect()
}

fn set<'a>(names: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    names.into_iter().map(str::to_owned).collect()
}

/// Each public phone method of `prelude.js` with the option keys it takes.
fn prelude_phone_methods(prelude: &str) -> BTreeMap<String, BTreeSet<String>> {
    let phone = between(prelude, "const __phone = (bound) => {", "\nconst __");
    let surface = between(phone, "  const surface = {\n", "\n  };");
    let mut methods: BTreeMap<String, String> = BTreeMap::new();
    let mut current = None;
    for line in surface.lines() {
        let name = line.strip_prefix("    ").map(ident).unwrap_or_default();
        let rest = line.get(4 + name.len()..).unwrap_or_default();
        if !name.is_empty() && (rest.starts_with(": (") || rest.starts_with(": async (")) {
            current = Some(name.to_owned());
        }
        if let Some(name) = &current {
            let body = methods.entry(name.clone()).or_default();
            body.push_str(line);
            body.push('\n');
        }
    }
    methods
        .into_iter()
        .map(|(name, mut body)| {
            if body.contains("__phoneWaitText(") {
                body.push_str(between(prelude, "const __phoneWaitText =", "\n};"));
            }
            let options = body
                .split("__only(")
                .skip(1)
                .flat_map(|call| literals(between(call, "[", "]"), '\''))
                .map(str::to_owned)
                .collect();
            (name, options)
        })
        .collect()
}

/// The raw string constant `name` of the MCP catalog crate.
fn catalog_const<'a>(catalog: &'a str, name: &str) -> &'a str {
    between(catalog, &format!("pub const {name}: &str = r#\""), "\"#;")
}

/// Fails unless each method has a line of its own in `lines` that also names its options.
fn assert_methods_and_options(
    label: &str,
    methods: &BTreeMap<String, BTreeSet<String>>,
    lines: &BTreeMap<String, &str>,
) {
    assert_eq!(
        lines.keys().collect::<Vec<_>>(),
        methods.keys().collect::<Vec<_>>(),
        "{label} lists exactly the phone methods of prelude.js"
    );
    for (method, options) in methods {
        for option in options {
            assert!(
                lines[method].contains(&format!("{option}?"))
                    || lines[method].contains(&format!("{option}:"))
                    || lines[method].contains(&format!("{option},")),
                "{label}: phone.{method} takes `{option}`, but its line does not say so: {}",
                lines[method]
            );
        }
    }
    assert!(
        lines["fillSecret"].contains("target?"),
        "{label}: phone.fillSecret takes a target"
    );
}

#[test]
fn every_phone_method_and_option_of_the_prelude_is_published_everywhere() {
    let prelude = read("crates/goat2-screen-cell/src/prelude.js");
    let methods = prelude_phone_methods(&prelude);
    assert!(
        methods.contains_key("scrollUntilVisible") && methods["tap"].contains("holdMs"),
        "the prelude parser found the surface: {methods:?}"
    );
    let names: BTreeSet<String> = methods.keys().cloned().collect();

    let phone = between(&prelude, "const __phone = (bound) => {", "\nconst __");
    let capabilities = between(phone, "capabilities: __guestValue([", "])");
    assert_eq!(set(literals(capabilities, '\'')), names, "capabilities");

    let catalog = read("crates/goat2-host-mcp-catalog/src/lib.rs");
    let full = between(
        catalog_const(&catalog, "SCREEN_TARGET_API"),
        "interface Phone {",
        "\n}",
    );
    let full_lines = full
        .lines()
        .skip(1)
        .map(|line| (ident(line.trim_start()).to_owned(), line))
        .collect();
    assert_methods_and_options("SCREEN_TARGET_API Phone", &methods, &full_lines);

    let compact = between(
        catalog_const(&catalog, "SCREEN_TARGET_API_CORE"),
        "interface Phone{",
        "}\n",
    );
    let compact_names = compact
        .split(';')
        .filter(|member| member.contains('('))
        .map(|member| ident(member).to_owned())
        .collect::<BTreeSet<_>>();
    assert_eq!(compact_names, names, "SCREEN_TARGET_API_CORE Phone");

    let topic = catalog_const(&catalog, "SCREEN_TARGET_API_PHONE");
    let topic_lines = topic
        .lines()
        .filter_map(|line| line.strip_prefix("// - phone."))
        .map(|line| (ident(line).to_owned(), line))
        .collect();
    assert_methods_and_options("SCREEN_TARGET_API_PHONE", &methods, &topic_lines);

    let reference = between(
        PHONE_USE_REFERENCE_MD,
        "**Complete `Phone` method surface**",
        "\n## ",
    );
    let reference_lines = reference
        .lines()
        .filter_map(|line| line.strip_prefix("  - `await phone."))
        .map(|line| (ident(line).to_owned(), line))
        .collect();
    assert_methods_and_options("references/phone.md", &methods, &reference_lines);

    for name in &names {
        assert!(
            PHONE_USE_SKILL_MD.contains(&format!("phone.{name}(")),
            "phone-use SKILL.md must name phone.{name}()"
        );
    }
    // Hints for the names of other surfaces are never advertised as methods.
    for hint in ["status", "screenshot", "click", "scroll", "close"] {
        assert!(!names.contains(hint), "{hint} is a hint, not a method");
        for (label, text) in [
            ("SCREEN_TARGET_API_PHONE", topic),
            ("references/phone.md", PHONE_USE_REFERENCE_MD),
            ("phone-use SKILL.md", PHONE_USE_SKILL_MD),
        ] {
            assert!(!text.contains(&format!("await phone.{hint}(")), "{label}");
        }
    }
}

/// Codes of the phone path that a cell never sees, and why.
const INTERNAL_ONLY: &[(&str, &str)] = &[
    (
        "password_fill_failed",
        "phone_fill_login has no screen.phone() method",
    ),
    (
        "operation_id_conflict",
        "only host callers choose an operation id",
    ),
    (
        "remote_phone_bad_caller",
        "the calling host, never the cell, names the caller",
    ),
];

/// The first element of each `=> (code, message, next step)` arm, with the arm's raw names.
fn catalog_arms(source: &str) -> Vec<(BTreeSet<String>, BTreeSet<String>)> {
    let body = between(source, "fn static_refusal_info(", "\n}\n");
    let mut arms = Vec::new();
    let mut raw_from = 0;
    for (at, _) in body.match_indices("=> (") {
        // The arm's patterns follow the previous arm's closing "),".
        let patterns = &body[raw_from..at];
        let patterns = patterns.rsplit_once("),\n").map_or(patterns, |(_, p)| p);
        let value = &body[at + 4..];
        let first = &value[..value.find(',').unwrap_or(value.len())];
        arms.push((set(literals(patterns, '"')), set(literals(first, '"'))));
        raw_from = at + 4;
    }
    arms
}

/// Every code a production file of the phone path can put in an error.
fn emitted_codes(source: &str) -> BTreeSet<String> {
    let mut codes = BTreeSet::new();
    for marker in [
        "PhoneError::new(",
        "PhoneError::not_sent(",
        "refused(",
        "code: ",
        "\"code\":",
    ] {
        for (at, _) in source.match_indices(marker) {
            let rest = source[at + marker.len()..].trim_start();
            if let Some(rest) = rest.strip_prefix('"') {
                codes.insert(rest.split('"').next().unwrap_or_default().to_owned());
            }
        }
    }
    codes
}

/// The strings matched on by `match code` in the function that starts with `signature`.
fn matched_codes(source: &str, signature: &str) -> BTreeSet<String> {
    between(source, signature, "\n}\n")
        .lines()
        .filter_map(|line| line.split_once("=>"))
        .flat_map(|(pattern, _)| literals(pattern, '"'))
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_public_phone_refusal_code_is_documented() {
    const SCREEN: &str = "crates/goat2-host-screen/src/screen";
    let mut codes = BTreeSet::new();
    let mut files = vec![
        format!("{SCREEN}/child/phone_call.rs"),
        "crates/goat2-host-ports/src/phone_policy.rs".to_owned(),
    ];
    for entry in std::fs::read_dir(root().join(SCREEN)).expect("screen sources") {
        let name = entry
            .expect("entry")
            .file_name()
            .into_string()
            .expect("name");
        if name.starts_with("phone_") && name.ends_with(".rs") && !name.contains("_tests") {
            files.push(format!("{SCREEN}/{name}"));
        }
    }
    for file in &files {
        codes.extend(emitted_codes(&read(file)));
    }
    let remote = read(&format!("{SCREEN}/phone_remote.rs"));
    codes.extend(matched_codes(&remote, "fn refusal_text("));
    codes.extend(matched_codes(&remote, "fn transport_error("));
    let wire = read("crates/goat2-contracts/src/remote_phone.rs");
    codes.extend(set(literals(
        between(&wire, "pub fn reason(self)", "\n    }\n"),
        '"',
    )));
    let arms = catalog_arms(&read(&format!("{SCREEN}/phone_engine_refusals.rs")));
    for (_, public) in &arms {
        codes.extend(public.iter().cloned());
    }
    for expected in [
        "wait_auth_required",
        "secure_overlay_detected",
        "scroll_ref_unsupported",
        "human_input_active",
        "device_paused",
        "live_access_off",
        "remote_phone_unknown_arg",
        "image_too_large",
    ] {
        assert!(codes.contains(expected), "the scan finds {expected}");
    }

    let section = between(
        SCREEN_ERRORS_REFERENCE_MD,
        "## Phone refusal codes",
        "\n## ",
    );
    let documented = set(literals(section, '`'));
    let internal = set(INTERNAL_ONLY.iter().map(|(code, _)| *code));
    let missing: Vec<_> = codes
        .iter()
        .filter(|code| !documented.contains(*code) && !internal.contains(*code))
        .collect();
    assert!(
        missing.is_empty(),
        "document these phone codes in references/errors.md, or list them as internal only: {missing:?}"
    );
    for (code, why) in INTERNAL_ONLY {
        assert!(
            codes.contains(*code),
            "{code} is gone; drop it from the list"
        );
        assert!(!documented.contains(*code), "{code} is internal: {why}");
    }

    // A name that only appears as rawCode or detail is documented on that line alone.
    let raw_line = section
        .lines()
        .find(|line| line.contains("`rawCode`"))
        .expect("errors.md explains rawCode");
    let elsewhere = set(literals(&section.replace(raw_line, ""), '`'));
    let on_raw_line = set(literals(raw_line, '`'));
    for raw in arms.iter().flat_map(|(raw, _)| raw) {
        if codes.contains(raw) {
            continue;
        }
        assert!(
            !elsewhere.contains(raw),
            "`{raw}` is never an error code; errors.md may name it only on the rawCode line"
        );
        assert!(on_raw_line.contains(raw), "rawCode line misses `{raw}`");
    }

    // Codes of every cell, met on the phone path too.
    for code in ["script_error", "not_run", "call_limit"] {
        assert!(
            SCREEN_ERRORS_REFERENCE_MD.contains(&format!("- `{code}`")),
            "references/errors.md must document {code}"
        );
    }
}

#[test]
fn phone_guides_state_the_limits_and_defaults_of_the_code() {
    let guides = [
        ("screen-code SKILL.md", SCREEN_CODE_SKILL_MD),
        ("phone-use SKILL.md", PHONE_USE_SKILL_MD),
        ("references/phone.md", PHONE_USE_REFERENCE_MD),
        ("references/errors.md", SCREEN_ERRORS_REFERENCE_MD),
    ];
    for (label, text) in guides {
        for stale in ["all 13", "13 engine codes", "banner_guard", "displayId"] {
            assert!(!text.contains(stale), "{label} still says `{stale}`");
        }
    }
    assert!(!SCREEN_CODE_SKILL_MD.contains("physical phones stay read-only"));
    assert!(SCREEN_CODE_SKILL_MD.contains("screen.phone({deviceId?, host?})"));
    for required in [
        // Input needs time to be seen.
        "10 s",
        "2 s",
        // The swipe clamp.
        "60 to 5000 ms",
        // Control leases.
        "outlives its cell",
        "survives unplugging",
        // Clipboard and scroll outcomes.
        "refused by default",
        "found: false",
        "scroll_not_found",
    ] {
        assert!(
            PHONE_USE_REFERENCE_MD.contains(required),
            "references/phone.md must state `{required}`"
        );
    }
}
