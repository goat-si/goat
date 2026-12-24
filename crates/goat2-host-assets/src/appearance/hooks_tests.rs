//! Keeps THEME_CSS_HOOKS true: every documented selector exists in the web source and may be styled.

use goat2_contracts::{THEME_COLOR_ROLES, THEME_CSS_HOOKS};
use std::path::{Path, PathBuf};

/// Selectors of the inline-mark work that lands next to this list; until then the web source has none.
const NOT_YET_IN_WEB: &[&str] = &[
    "[data-has-mark-rank]",
    "[data-mark-rank]",
    "[data-mark-tone]",
];

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

/// Everything the web app is built from; not tests, and not the client's own list of selectors.
fn web_source(dir: &Path, out: &mut String) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap().to_str().unwrap();
        if path.is_dir() {
            if name != "__tests__" && name != "fake-host" {
                web_source(&path, out);
            }
        } else if name.ends_with(".tsx") || name.ends_with(".ts") {
            let is_app = !name.contains(".test.") && name != "themeCssSanitizer.ts";
            if is_app {
                out.push_str(&std::fs::read_to_string(&path).unwrap());
            }
        }
    }
}

/// Whether some component writes what the selector looks for.
fn is_written(selector: &str, source: &str) -> bool {
    let attribute = selector.strip_prefix('[').and_then(|s| s.strip_suffix(']'));
    let Some(attribute) = attribute else {
        return source.contains(selector.trim_start_matches('.'));
    };
    let Some((name, value)) = attribute.split_once('=') else {
        return source.contains(attribute);
    };
    let value = value.trim_matches('"');
    source.contains(attribute)
        // "data-slot": "button"
        || source.contains(&format!("\"{name}\": \"{value}\""))
        // workspaceAreaProps("conversation", ...)
        || (name == "data-workspace-area" && source.contains(&format!("workspaceAreaProps(\"{value}\"")))
        // data-message-role={message.role}
        || (name == "data-message-role" && source.contains("data-message-role={"))
}

#[test]
fn every_documented_selector_is_in_the_web_source() {
    let mut source = String::new();
    web_source(&repo("apps/web/src"), &mut source);
    let missing: Vec<&str> = THEME_CSS_HOOKS
        .iter()
        .map(|hook| hook.selector)
        .filter(|selector| !is_written(selector, &source) && !NOT_YET_IN_WEB.contains(selector))
        .collect();
    assert!(
        missing.is_empty(),
        "the web app no longer draws {missing:?}: themes that style them break. Bring them back, or remove them from THEME_CSS_HOOKS on purpose."
    );
}

#[test]
fn every_documented_selector_may_be_styled() {
    let mut seen = std::collections::BTreeSet::new();
    for hook in THEME_CSS_HOOKS {
        assert!(
            seen.insert(hook.selector),
            "{} is listed twice",
            hook.selector
        );
        let css = format!(
            "{} {{ color: #111111; background-color: #ffffff; border-color: #cccccc; }}",
            hook.selector
        );
        super::css_guard::checked_theme_css(&css)
            .unwrap_or_else(|why| panic!("{}: {why}", hook.selector));
    }
}

#[test]
fn the_color_roles_are_those_of_the_clients() {
    let source =
        std::fs::read_to_string(repo("packages/goat2-client/src/shared/themePalettes.ts")).unwrap();
    let list = source.split("THEME_COLOR_ROLES = [").nth(1).unwrap();
    let list = list.split(']').next().unwrap();
    let roles: Vec<&str> = list.split('"').skip(1).step_by(2).collect();
    assert_eq!(roles, THEME_COLOR_ROLES);
}
