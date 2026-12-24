use super::*;
use goat2_contracts::THEME_COLOR_ROLES;
use goat2_host_kit::appearance_sanitizer::{
    contrast_ratio, parse_css_color, validate_theme_colors,
};

const NOW: &str = "2026-12-24T00:00:00.000Z";

fn contrast(a: &str, b: &str) -> f64 {
    contrast_ratio(parse_css_color(a).unwrap(), parse_css_color(b).unwrap())
}

#[derive(serde::Deserialize)]
struct Expected {
    id: String,
    label: String,
    appearance: String,
    colors: AppearanceThemeColors,
}

#[derive(serde::Deserialize)]
struct Vector {
    theme: Value,
    expected: Expected,
}

/// The web client's own results (scripts/theme-import-vectors.ts).
#[test]
fn every_theme_gets_the_colors_the_web_client_gives_it() {
    let vectors: Vec<Vector> =
        serde_json::from_str(include_str!("fixtures/vscode_theme_vectors.json")).unwrap();
    assert!(vectors.len() >= 60);
    let mut repaired = 0;
    for Vector { theme, expected } in vectors {
        let got = import_theme_value(&theme, None, NOW).unwrap();
        let label = &expected.label;
        assert_eq!((&got.id, &got.label), (&expected.id, label));
        assert_eq!(got.appearance, expected.appearance, "{label}");
        assert_eq!(
            got.colors.keys().collect::<Vec<_>>(),
            expected.colors.keys().collect::<Vec<_>>()
        );
        for (role, want) in &expected.colors {
            let color = &got.colors[role];
            // The one difference: text that would not be readable on its surface.
            let web_unreadable = match role.as_str() {
                "surface" => contrast(want, &expected.colors["text"]) < 4.5,
                "codeForeground" => contrast(want, &expected.colors["codeBackground"]) < 4.5,
                "messageForeground" => contrast(want, &expected.colors["messageSurface"]) < 4.5,
                _ => false,
            };
            if web_unreadable {
                repaired += 1;
            } else {
                assert_eq!(color, want, "{label}: {role}");
            }
        }
        validate_theme_colors(&got.colors).unwrap_or_else(|e| panic!("{label}: {e}"));
    }
    assert!(repaired > 0, "the vectors no longer cover the repair");
}

#[test]
fn a_theme_sets_every_role_and_only_those() {
    let theme =
        import_vscode_theme(r##"{"colors": {"editor.background": "#123"}}"##, None, NOW).unwrap();
    let mut roles = THEME_COLOR_ROLES.to_vec();
    roles.sort_unstable();
    assert_eq!(
        theme.colors.keys().map(String::as_str).collect::<Vec<_>>(),
        roles
    );
    assert_eq!(theme.label, "VS Code theme");
}

#[test]
fn comments_trailing_commas_and_a_byte_order_mark_are_read() {
    let source = "\u{FEFF}{ // night\n \"name\": \"N // \\\" /* x */\", /* a, */ \"colors\": {\n\"editor.background\": \"#101010\",\n},\n}";
    let theme = import_vscode_theme(source, Some("file.json"), NOW).unwrap();
    assert_eq!(theme.label, "N // \" /* x */");
}

#[test]
fn a_file_without_a_name_takes_the_files_name() {
    let named = |name: &str| {
        import_vscode_theme(
            r##"{"colors": {"editor.background": "#101010"}}"##,
            Some(name),
            NOW,
        )
        .unwrap()
    };
    assert_eq!(named("solarized-dark.json").label, "Solarized Dark");
    assert_eq!(named("solarized-dark.json").id, "custom-solarized-dark");
    // A built-in theme's id stays free for it.
    assert_eq!(named("grove.json").id, "custom-grove-vscode");
}

#[test]
fn what_is_not_a_theme_is_refused() {
    let import = |s: &str| import_vscode_theme(s, None, NOW).unwrap_err();
    for bad in [
        "",
        "{",
        "{\"a\": 1,, }",
        "[,]",
        "{,}",
        "{\"a\": 1 2}",
        "{\"a\": \"open",
        "/* open",
        "{} x",
        "{\"a\" 1}",
    ] {
        assert_eq!(import(bad), ThemeImportError::InvalidJson, "{bad:?}");
    }
    assert_eq!(import(&"[".repeat(100_000)), ThemeImportError::InvalidJson);
    for bad in ["[]", "1", "{}", r##"{"colors": {"canvas": "#fff"}}"##] {
        assert_eq!(import(bad), ThemeImportError::NotATheme, "{bad}");
    }
    for bad in [
        r#"{"tokenColors": []}"#,
        r#"{"colors": {"editor.background": "red"}}"#,
        // Too large for any color: the math on it would overflow into black on black.
        r#"{"colors": {"editor.background": "color(srgb 1e308 1e308 1e308)"}}"#,
    ] {
        assert_eq!(import(bad), ThemeImportError::NoBackground, "{bad}");
    }
    assert_eq!(
        import(&" ".repeat(MAX_THEME_FILE_BYTES + 1)),
        ThemeImportError::TooLarge
    );
}
