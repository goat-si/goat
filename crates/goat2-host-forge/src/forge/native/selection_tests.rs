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
        for provider in NativeProvider::ALL {
            assert!(selection.is_native(provider), "{value:?} {provider:?}");
        }
    }
}

// Step 6B: the Node forge helper is gone, so the former escape hatch is refused loudly with a
// migration error instead of being ignored (Step 6A audit, decision 2).
#[test]
fn the_former_escape_hatch_is_refused_with_a_migration_error() {
    for value in [
        "0", "off", " OFF ", "false", "False", "helper", " Helper", "none", " NONE ",
    ] {
        let error = NativeSelection::parse(Some(value)).unwrap_err();
        assert_eq!(error, NativeConfigError::HelperRemoved, "{value:?}");
        let message = error.to_string();
        assert!(message.starts_with("GOAT2_FORGE_NATIVE asks for the Node forge helper"));
        assert!(message.contains("unset it"), "{message}");
    }
}

#[test]
fn a_partial_list_would_need_the_removed_helper_and_is_refused() {
    for value in [
        "github",
        "github,gitlab",
        "azure-devops, bitbucket ,forgejo",
    ] {
        assert_eq!(
            NativeSelection::parse(Some(value)),
            Err(NativeConfigError::HelperRemoved),
            "{value}"
        );
    }
    let every = NativeProvider::ALL.map(NativeProvider::slug).join(",");
    assert_eq!(
        NativeSelection::parse(Some(&every)),
        Ok(NativeSelection::all())
    );
    let shuffled = " Cursor-Origin,gitcafe,FORGEJO,bitbucket,azure-devops,gitlab,github ";
    assert_eq!(
        NativeSelection::parse(Some(shuffled)),
        Ok(NativeSelection::all())
    );
}

#[test]
fn of_selects_exactly_the_named_providers() {
    let selection = NativeSelection::of([
        NativeProvider::Github,
        NativeProvider::Gitlab,
        NativeProvider::AzureDevops,
    ]);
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
fn slugs_round_trip_and_match_the_retired_helper_registry() {
    // apps/forge-helper/src/drivers/registry.ts kinds @ 82fda87602.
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
