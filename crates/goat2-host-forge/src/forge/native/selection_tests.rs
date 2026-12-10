use super::selection::*;

#[test]
fn unset_and_blank_route_every_provider_natively_by_default() {
    for value in [
        None,
        Some(""),
        Some("   "),
        Some("all"),
        Some("1"),
        Some(" On "),
        Some("TRUE"),
    ] {
        let selection = NativeSelection::parse(value).unwrap();
        assert_eq!(selection, NativeSelection::all(), "{value:?}");
        assert!(!selection.uses_helper(), "{value:?}");
        for provider in NativeProvider::ALL {
            assert!(selection.is_native(provider), "{value:?} {provider:?}");
        }
    }
}

#[test]
fn the_escape_hatch_keeps_every_provider_on_the_helper() {
    for value in [
        "0", "off", " OFF ", "false", "False", "helper", " Helper", "none", " NONE ",
    ] {
        let selection = NativeSelection::parse(Some(value)).unwrap();
        assert!(selection.is_helper_only(), "{value:?}");
        assert!(selection.uses_helper(), "{value:?}");
        assert_eq!(selection, NativeSelection::helper_only());
    }
}

#[test]
fn a_partial_list_still_needs_the_helper_for_the_rest() {
    let selection = NativeSelection::parse(Some("github,gitlab")).unwrap();
    assert!(selection.uses_helper());
    let every = NativeProvider::ALL.map(NativeProvider::slug).join(",");
    let selection = NativeSelection::parse(Some(&every)).unwrap();
    assert_eq!(selection, NativeSelection::all());
    assert!(!selection.uses_helper());
}

#[test]
fn all_selects_every_helper_provider() {
    let selection = NativeSelection::parse(Some(" All ")).unwrap();
    assert_eq!(selection, NativeSelection::all());
    for provider in NativeProvider::ALL {
        assert!(selection.is_native(provider));
    }
}

#[test]
fn a_list_selects_exactly_the_named_providers() {
    let selection = NativeSelection::parse(Some("github, GitLab ,azure-devops")).unwrap();
    assert_eq!(
        selection.providers().collect::<Vec<_>>(),
        vec![
            NativeProvider::Github,
            NativeProvider::Gitlab,
            NativeProvider::AzureDevops
        ]
    );
    assert!(!selection.is_native(NativeProvider::Forgejo));
    assert!(!selection.is_native(NativeProvider::CursorOrigin));
}

#[test]
fn slugs_round_trip_and_match_the_helper_registry() {
    // apps/forge-helper/src/drivers/registry.ts `kinds`.
    let helper_kinds = [
        "github",
        "cursor-origin",
        "gitlab",
        "gitcafe",
        "forgejo",
        "bitbucket",
        "azure-devops",
    ];
    for kind in helper_kinds {
        let provider = NativeProvider::from_slug(kind).expect(kind);
        assert_eq!(provider.slug(), kind);
    }
    assert_eq!(NativeProvider::ALL.len(), helper_kinds.len());
    assert_eq!(NativeProvider::from_slug("GitHub"), None);
    assert_eq!(NativeProvider::from_slug("gitea"), None);
}

#[test]
fn anything_else_is_an_error() {
    let cases: [(&str, NativeConfigError); 11] = [
        (
            "github,gitea",
            NativeConfigError::UnknownProvider("gitea".into()),
        ),
        (
            "github;gitlab",
            NativeConfigError::UnknownProvider("github?gitlab".into()),
        ),
        ("github,github", NativeConfigError::Duplicate("github")),
        ("github,,gitlab", NativeConfigError::EmptyItem),
        ("github,", NativeConfigError::EmptyItem),
        ("all,github", NativeConfigError::MixedKeyword),
        ("none,gitlab", NativeConfigError::MixedKeyword),
        ("github,0", NativeConfigError::MixedKeyword),
        ("helper,gitlab", NativeConfigError::MixedKeyword),
        ("off,on", NativeConfigError::MixedKeyword),
        ("yes", NativeConfigError::UnknownProvider("yes".into())),
    ];
    for (value, expected) in cases {
        assert_eq!(
            NativeSelection::parse(Some(value)),
            Err(expected),
            "{value}"
        );
    }
    assert_eq!(
        NativeSelection::parse(Some(&"github,".repeat(100))),
        Err(NativeConfigError::TooLong)
    );
}

#[test]
fn errors_echo_only_a_short_slug_shaped_item() {
    let error = NativeSelection::parse(Some("ghp_secretvalue/with spaces and more text after it"))
        .unwrap_err();
    let NativeConfigError::UnknownProvider(echo) = &error else {
        panic!("{error:?}");
    };
    assert!(echo.chars().count() <= 32);
    assert!(
        echo.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '?'))
    );
    assert!(
        error
            .to_string()
            .starts_with("GOAT2_FORGE_NATIVE names an unknown")
    );
}
