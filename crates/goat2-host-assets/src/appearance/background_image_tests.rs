use super::*;
use goat2_contracts::{AppearanceThemeAction, ClientAppearancePatch};
use goat2_host_kit::appearance_review::AgentAppearanceWrite;

fn theme(id: &str) -> EnvironmentThemeRecord {
    serde_json::from_value(serde_json::json!({
        "id": id, "label": id, "appearance": "dark",
        "colors": {"canvas": "#101010", "text": "#f0f0f0"}, "updatedAt": "2026-12-24T00:00:00.000Z"
    }))
    .unwrap()
}

fn png(width: u32, height: u32, len: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.resize(len.max(33), 0);
    bytes
}

fn save_themes(store: &AppearanceStore, themes: Vec<EnvironmentThemeRecord>) {
    store
        .update_person_appearance(ClientAppearancePatch {
            custom_themes: Some(themes),
            ..Default::default()
        })
        .unwrap();
}

fn open(themes: &[&str]) -> (tempfile::TempDir, AppearanceStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = AppearanceStore::open(dir.path());
    save_themes(&store, themes.iter().map(|id| theme(id)).collect());
    (dir, store)
}

fn files(dir: &tempfile::TempDir) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.path().join("settings").join(DIR))
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().into_string().unwrap())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn a_picture_is_known_by_its_bytes_and_bounded() {
    assert_eq!(check_image(&png(8, 8, 0)), Ok(ThemeBackgroundMime::Png));
    assert_eq!(
        check_image(&png(8, 8, THEME_BACKGROUND_MAX_BYTES)),
        Ok(ThemeBackgroundMime::Png)
    );
    assert_eq!(
        check_image(&png(8, 8, THEME_BACKGROUND_MAX_BYTES + 1)),
        Err(BackgroundError::TooLarge)
    );
    assert_eq!(
        check_image(&png(20_000, 20_000, 0)),
        Err(BackgroundError::TooManyPixels)
    );
    for bytes in [
        &b""[..],
        b"GIF89a\x08\0\x08\0\0\0",
        b"<svg xmlns='http://www.w3.org/2000/svg'/>",
        b"<!doctype html><script>1</script>",
        b"\x89PNG\r\n\x1a\n",
        b"\xff\xd8\xff",
        b"RIFF\0\0\0\0WEBP",
        b"RIFF\0\0\0\0WAVEfmt ",
    ] {
        assert_eq!(
            check_image(bytes),
            Err(BackgroundError::NotAnImage),
            "{bytes:?}"
        );
    }
}

#[test]
fn theme_ids_never_reach_a_path() {
    let (dir, store) = open(&["dusk"]);
    for id in [
        "",
        "../dusk",
        "..",
        "a/b",
        "a\\b",
        "dusk\0",
        "%2e%2e",
        "dusk.png",
        &"a".repeat(129),
    ] {
        assert_eq!(
            store.save_background(id, &png(8, 8, 0)),
            Err(BackgroundError::InvalidThemeId),
            "{id:?}"
        );
        assert_eq!(
            store.remove_background(id),
            Err(BackgroundError::InvalidThemeId)
        );
        assert!(store.read_background(id, None).is_none());
    }
    assert_eq!(
        store.save_background("other", &png(8, 8, 0)),
        Err(BackgroundError::ThemeNotFound)
    );
    assert!(files(&dir).is_empty());
}

#[test]
fn a_file_name_edited_in_the_settings_opens_nothing() {
    let (dir, store) = open(&["dusk"]);
    store.save_background("dusk", &png(8, 8, 0)).unwrap();
    std::fs::write(dir.path().join("secret.png"), png(8, 8, 0)).unwrap();
    for name in ["../../secret.png", "/etc/passwd", "bg_../../../secret.png"] {
        store
            .update_client(|s| {
                s.custom_themes[0]
                    .background_image
                    .as_mut()
                    .unwrap()
                    .file_name = name.into();
            })
            .unwrap();
        assert!(store.read_background("dusk", None).is_none(), "{name}");
    }
}

#[test]
fn save_read_replace_and_remove() {
    let (dir, store) = open(&["dusk"]);
    let first = store.save_background("dusk", &png(8, 8, 0)).unwrap();
    let key = first.key().unwrap().to_owned();
    assert_eq!(
        first.url,
        format!("/api/appearance/themes/dusk/background?v={key}")
    );
    let (image, bytes) = store.read_background("dusk", Some(&key)).unwrap();
    assert_eq!((image, bytes), (first.clone(), png(8, 8, 0)));
    assert!(store.read_background("dusk", Some("0")).is_none());

    let second = store.save_background("dusk", &png(9, 9, 0)).unwrap();
    assert_ne!(first.file_name, second.file_name);
    assert_eq!(files(&dir), [second.file_name.as_str()]);
    assert!(store.read_background("dusk", Some(&key)).is_none());

    assert_eq!(store.remove_background("dusk"), Ok(true));
    assert_eq!(store.remove_background("dusk"), Ok(false));
    assert!(files(&dir).is_empty());
}

#[test]
fn a_client_that_rebuilds_its_list_keeps_the_pictures() {
    let (dir, store) = open(&["dusk", "dawn"]);
    let picture = store.save_background("dusk", &png(8, 8, 0)).unwrap();
    // A client that does not know pictures sends the list without them.
    save_themes(&store, vec![theme("dusk"), theme("dawn"), theme("noon")]);
    assert_eq!(
        store.read_client().custom_themes[0].background_image,
        Some(picture.clone())
    );
    // One that does may change the opacity and nothing else.
    let mut sent = theme("dusk");
    sent.background_image = Some(ThemeBackgroundImage {
        file_name: "../x".into(),
        mime_type: ThemeBackgroundMime::Webp,
        url: "https://e.example/x".into(),
        opacity: Some(goat2_contracts::BackgroundOpacity(7.0)),
    });
    let mut stranger = theme("dawn");
    stranger.background_image = sent.background_image.clone();
    save_themes(&store, vec![sent, stranger]);
    let saved = store.read_client().custom_themes;
    assert_eq!(
        saved[0].background_image,
        Some(ThemeBackgroundImage {
            opacity: Some(goat2_contracts::BackgroundOpacity(1.0)),
            ..picture
        })
    );
    assert_eq!(saved[1].background_image, None);
    // Removing the theme removes its picture.
    save_themes(&store, vec![theme("dawn")]);
    assert!(files(&dir).is_empty());
}

#[test]
fn keep_revert_and_restore_still_find_their_picture() {
    let (dir, store) = open(&[]);
    let agent = |id: &str| AgentAppearanceWrite {
        theme: Some(Some(EnvironmentThemeRecord {
            updated_at: uuid::Uuid::new_v4().to_string(),
            ..theme(id)
        })),
        layout: None,
    };
    let person = |action: AppearanceThemeAction| {
        store
            .update_person_appearance(ClientAppearancePatch {
                theme_action: Some(action),
                ..Default::default()
            })
            .unwrap()
    };
    let (_, review) = store.apply_agent_write(agent("warm")).unwrap();
    person(AppearanceThemeAction::Keep {
        generation: review.generation,
        save_as: None,
    });
    let old = store.save_background("warm", &png(8, 8, 0)).unwrap();
    // The same id again keeps the picture; a new picture during the review leaves the old one for Revert.
    let (saved, review) = store.apply_agent_write(agent("warm")).unwrap();
    assert_eq!(
        saved.environment_theme.unwrap().background_image,
        Some(old.clone())
    );
    let new = store.save_background("warm", &png(9, 9, 0)).unwrap();
    assert_eq!(files(&dir).len(), 2);
    let back = person(AppearanceThemeAction::Revert {
        generation: review.generation,
    });
    assert_eq!(
        back.environment_theme.unwrap().background_image,
        Some(old.clone())
    );
    assert!(store.read_background("warm", old.key()).is_some());
    assert_eq!(files(&dir), [old.file_name.as_str()], "{new:?} is gone");
    // Another theme, kept: the old look is in the history with its picture.
    let (_, review) = store.apply_agent_write(agent("cold")).unwrap();
    let kept = person(AppearanceThemeAction::Keep {
        generation: review.generation,
        save_as: Some(goat2_contracts::AppearanceThemeSaveAs {
            id: "my-cold".into(),
            label: "Cold".into(),
        }),
    });
    assert_eq!(files(&dir), [old.file_name.as_str()]);
    let restored = person(AppearanceThemeAction::Restore {
        snapshot_id: kept.theme_history[0].id.clone(),
    });
    assert_eq!(
        restored.environment_theme.unwrap().background_image,
        Some(old.clone())
    );
    assert!(store.read_background("warm", None).is_some());
}

#[test]
fn a_saved_copy_shares_the_picture_under_its_own_url() {
    let (dir, store) = open(&[]);
    store.set_environment_theme(theme("warm")).unwrap();
    let picture = store.save_background("warm", &png(8, 8, 0)).unwrap();
    let (_, review) = store
        .apply_agent_write(AgentAppearanceWrite {
            theme: Some(Some(theme("warm"))),
            layout: None,
        })
        .unwrap();
    store
        .update_person_appearance(ClientAppearancePatch {
            theme_action: Some(AppearanceThemeAction::Keep {
                generation: review.generation,
                save_as: Some(goat2_contracts::AppearanceThemeSaveAs {
                    id: "copy".into(),
                    label: "Copy".into(),
                }),
            }),
            ..Default::default()
        })
        .unwrap();
    let copy = store.read_client().custom_themes[0]
        .background_image
        .clone()
        .unwrap();
    assert_eq!(copy.file_name, picture.file_name);
    assert!(
        copy.url
            .starts_with("/api/appearance/themes/copy/background?v=")
    );
    // Removing it from the original leaves the copy's.
    store.remove_background("warm").unwrap();
    assert!(store.read_background("copy", copy.key()).is_some());
    assert_eq!(files(&dir).len(), 1);
}

#[test]
fn cleanup_waits_while_the_settings_cannot_be_trusted() {
    let (dir, store) = open(&["dusk"]);
    store.save_background("dusk", &png(8, 8, 0)).unwrap();
    let settings = dir.path().join("settings").join("client.json");
    let good = std::fs::read(&settings).unwrap();
    for bad in [&b"{"[..], br#"{"version":9,"settings":{}}"#] {
        std::fs::write(&settings, bad).unwrap();
        AppearanceStore::open(dir.path()).sweep_backgrounds();
        store.sweep_backgrounds();
        assert_eq!(files(&dir).len(), 1);
    }
    std::fs::remove_file(&settings).unwrap();
    AppearanceStore::open(dir.path()).sweep_backgrounds();
    assert_eq!(files(&dir).len(), 1);
    // A picture only a part this build cannot read mentions stays too.
    let name = files(&dir)[0].clone();
    let mut json: serde_json::Value = serde_json::from_slice(&good).unwrap();
    json["settings"]["customThemes"][0]["backgroundImage"] =
        serde_json::json!({"kind": "newer", "file": name});
    std::fs::write(&settings, serde_json::to_vec(&json).unwrap()).unwrap();
    AppearanceStore::open(dir.path()).sweep_backgrounds();
    assert_eq!(files(&dir).len(), 1);
}

#[test]
fn a_failed_save_leaves_no_file_and_keeps_the_old_picture() {
    let (dir, store) = open(&["dusk"]);
    let old = store.save_background("dusk", &png(8, 8, 0)).unwrap();
    super::super::store::FAIL_NEXT_CLIENT_WRITE.with(|f| f.set(true));
    assert!(matches!(
        store.save_background("dusk", &png(9, 9, 0)),
        Err(BackgroundError::NotSaved(_))
    ));
    assert_eq!(files(&dir), [old.file_name]);
}

#[test]
fn the_number_of_pictures_is_bounded() {
    let ids: Vec<String> = (0..=MAX_THEME_BACKGROUNDS)
        .map(|i| format!("t{i}"))
        .collect();
    let (_dir, store) = open(&ids.iter().map(String::as_str).collect::<Vec<_>>());
    for id in &ids[..MAX_THEME_BACKGROUNDS] {
        store.save_background(id, &png(8, 8, 0)).unwrap();
    }
    assert_eq!(
        store.save_background(&ids[MAX_THEME_BACKGROUNDS], &png(8, 8, 0)),
        Err(BackgroundError::LimitReached)
    );
    assert!(store.save_background(&ids[0], &png(9, 9, 0)).is_ok());
}

#[test]
fn uploads_and_saves_at_once_never_lose_a_picture() {
    let (_dir, store) = open(&["a", "b", "c", "d"]);
    std::thread::scope(|scope| {
        for id in ["a", "b", "c", "d"] {
            let store = &store;
            scope.spawn(move || {
                for i in 0..20 {
                    store.save_background(id, &png(8 + i, 8, 0)).unwrap();
                    store.sweep_backgrounds();
                    assert!(store.read_background(id, None).is_some());
                }
            });
        }
        // A client that does not know pictures saves its whole list meanwhile; each save also cleans up.
        scope.spawn(|| {
            for _ in 0..80 {
                save_themes(&store, ["a", "b", "c", "d"].map(theme).to_vec());
            }
        });
    });
    for id in ["a", "b", "c", "d"] {
        assert!(store.read_background(id, None).is_some(), "{id}");
    }
}
