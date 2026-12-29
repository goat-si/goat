//! Check theme selectors against the CSS guard and color roles against the client.

use goat2_contracts::{THEME_COLOR_ROLES, THEME_CSS_HOOKS};
use std::path::{Path, PathBuf};

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

#[test]
fn documented_selectors_match_the_client_and_may_be_styled() {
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
    let client = std::fs::read_to_string(repo("packages/shared/src/themeCssHooks.ts")).unwrap();
    let selectors = client
        .lines()
        .filter_map(|line| line.trim().strip_prefix("hook("))
        .map(|args| {
            let selector = args.split(',').nth(1).unwrap().trim().trim_end_matches(')');
            selector.trim_matches(['\'', '"'])
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(seen, selectors);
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
