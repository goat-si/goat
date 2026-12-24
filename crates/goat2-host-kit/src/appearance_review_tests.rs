use super::*;
use goat2_contracts::{AppearanceThemeSaveAs, ComposerStyle};

fn t(s: i64) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-11T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
        + Duration::seconds(s)
}

fn theme(id: &str, at: i64) -> EnvironmentThemeRecord {
    EnvironmentThemeRecord {
        id: id.into(),
        label: id.into(),
        appearance: "dark".into(),
        colors: [
            ("canvas".to_owned(), "#101010".to_owned()),
            ("text".to_owned(), "#f0f0f0".to_owned()),
        ]
        .into_iter()
        .collect(),
        variants: None,
        css: None,
        marks: None,
        updated_at: stamp(t(at)),
    }
}

fn docked() -> AppearanceLayoutSlots {
    AppearanceLayoutSlots {
        composer_style: Some(ComposerStyle::Docked),
        ..AppearanceLayoutSlots::default()
    }
}

fn person_on_grove() -> ClientAppearanceSettings {
    ClientAppearanceSettings {
        theme_id: Some("grove".into()),
        ..ClientAppearanceSettings::default()
    }
}

fn write(
    theme_rec: Option<EnvironmentThemeRecord>,
    layout: Option<AppearanceLayoutSlots>,
) -> AgentAppearanceWrite {
    AgentAppearanceWrite {
        theme: theme_rec.map(Some),
        layout,
    }
}

fn ids() -> impl FnMut() -> String {
    let mut n = 0;
    move || {
        n += 1;
        format!("snap-{n}")
    }
}

#[test]
fn agent_write_snapshots_the_baseline_and_opens_a_review_with_a_hard_deadline() {
    let mut s = person_on_grove();
    let mut id = ids();
    let review = apply_agent_write(
        &mut s,
        write(Some(theme("warm", 0)), Some(docked())),
        t(0),
        &mut id,
    );
    assert_eq!(s.theme_id.as_deref(), Some("warm"));
    assert_eq!(s.layout, Some(docked()));
    assert_eq!(review.generation, 1);
    assert_eq!(review.expires_at, stamp(t(THEME_REVIEW_SECONDS)));
    assert_eq!(s.theme_history.len(), 1);
    assert_eq!(s.theme_history[0].theme_id.as_deref(), Some("grove"));

    // A second write 10 s later keeps the baseline and the deadline, bumps the generation, and
    // never puts the interim theme into history.
    let second = apply_agent_write(&mut s, write(Some(theme("loud", 10)), None), t(10), &mut id);
    assert_eq!(second.generation, 2);
    assert_eq!(second.snapshot_id, review.snapshot_id);
    assert_eq!(second.expires_at, review.expires_at);
    assert_eq!(s.theme_history.len(), 1);
    assert_eq!(s.layout, Some(docked()), "an absent layout is left alone");

    // At the deadline the host restores the person's confirmed look, not the interim one.
    assert!(!settle_expired(&mut s, t(14)));
    assert!(settle_expired(&mut s, t(15)));
    assert_eq!(s.theme_id.as_deref(), Some("grove"));
    assert_eq!(s.environment_theme, None);
    assert_eq!(s.layout, None);
    assert!(s.theme_review.is_none());
    assert!(
        s.theme_history.is_empty(),
        "the baseline came back out of history"
    );
}

#[test]
fn a_write_after_the_deadline_settles_first_and_opens_a_new_review() {
    let mut s = person_on_grove();
    let mut id = ids();
    apply_agent_write(&mut s, write(Some(theme("a", 0)), None), t(0), &mut id);
    let next = apply_agent_write(&mut s, write(Some(theme("b", 20)), None), t(20), &mut id);
    assert_eq!(next.expires_at, stamp(t(35)));
    assert_eq!(s.theme_history.len(), 1);
    assert_eq!(s.theme_history[0].theme_id.as_deref(), Some("grove"));
}

#[test]
fn keep_closes_only_the_matching_generation_and_save_as_copies_atomically() {
    let mut s = person_on_grove();
    let mut id = ids();
    apply_agent_write(&mut s, write(Some(theme("warm", 0)), None), t(0), &mut id);
    apply_agent_write(&mut s, write(Some(theme("warmer", 1)), None), t(1), &mut id);
    // A window still showing generation 1 keeps nothing.
    let stale = AppearanceThemeAction::Keep {
        generation: 1,
        save_as: Some(AppearanceThemeSaveAs {
            id: "custom-old".into(),
            label: "Old".into(),
        }),
    };
    assert_eq!(apply_person_action(&mut s, stale, t(2), &mut id), Ok(false));
    assert!(s.theme_review.is_some());
    assert!(s.custom_themes.is_empty());
    let keep = AppearanceThemeAction::Keep {
        generation: 2,
        save_as: Some(AppearanceThemeSaveAs {
            id: "custom-warmer".into(),
            label: "Warmer".into(),
        }),
    };
    assert_eq!(apply_person_action(&mut s, keep, t(3), &mut id), Ok(true));
    assert!(s.theme_review.is_none());
    assert_eq!(s.custom_themes.len(), 1);
    assert_eq!(s.custom_themes[0].id, "custom-warmer");
    assert_eq!(s.custom_themes[0].colors, theme("warmer", 1).colors);
    // The kept theme stays; the expiry no longer touches it.
    assert!(!settle_expired(&mut s, t(60)));
    assert_eq!(s.theme_id.as_deref(), Some("warmer"));
    // The baseline stays reachable in history.
    assert_eq!(s.theme_history[0].theme_id.as_deref(), Some("grove"));
}

#[test]
fn keep_and_revert_from_two_windows_cannot_fight() {
    let mut s = person_on_grove();
    let mut id = ids();
    let review = apply_agent_write(&mut s, write(Some(theme("warm", 0)), None), t(0), &mut id);
    let keep = AppearanceThemeAction::Keep {
        generation: review.generation,
        save_as: None,
    };
    let revert = AppearanceThemeAction::Revert {
        generation: review.generation,
    };
    assert_eq!(apply_person_action(&mut s, keep, t(5), &mut id), Ok(true));
    assert_eq!(
        apply_person_action(&mut s, revert, t(5), &mut id),
        Ok(false)
    );
    assert_eq!(s.theme_id.as_deref(), Some("warm"));

    // And the other order: revert first, then a late keep for the same generation is a no-op.
    let mut s = person_on_grove();
    let review = apply_agent_write(&mut s, write(Some(theme("warm", 0)), None), t(0), &mut id);
    let revert = AppearanceThemeAction::Revert {
        generation: review.generation,
    };
    let keep = AppearanceThemeAction::Keep {
        generation: review.generation,
        save_as: None,
    };
    assert_eq!(apply_person_action(&mut s, revert, t(5), &mut id), Ok(true));
    assert_eq!(s.theme_id.as_deref(), Some("grove"));
    assert_eq!(apply_person_action(&mut s, keep, t(5), &mut id), Ok(false));
    assert_eq!(s.theme_id.as_deref(), Some("grove"));
}

#[test]
fn a_late_answer_to_an_old_review_never_matches_a_newer_one() {
    let mut s = person_on_grove();
    let mut id = ids();
    let first = apply_agent_write(&mut s, write(Some(theme("a", 0)), None), t(0), &mut id);
    let keep = AppearanceThemeAction::Keep {
        generation: first.generation,
        save_as: None,
    };
    apply_person_action(&mut s, keep, t(1), &mut id).unwrap();
    let second = apply_agent_write(&mut s, write(Some(theme("b", 2)), None), t(2), &mut id);
    assert!(second.generation > first.generation);
    let late = AppearanceThemeAction::Revert {
        generation: first.generation,
    };
    assert_eq!(apply_person_action(&mut s, late, t(3), &mut id), Ok(false));
    assert_eq!(s.theme_id.as_deref(), Some("b"));
}

#[test]
fn a_change_the_review_did_not_make_is_never_overwritten() {
    // An older build (or any path that does not know the review) changed the palette after the
    // agent's write. The deadline must close the review without restoring the stale baseline.
    let mut s = person_on_grove();
    let mut id = ids();
    apply_agent_write(&mut s, write(Some(theme("warm", 0)), None), t(0), &mut id);
    s.theme_id = Some("iris".into());
    assert!(settle_expired(&mut s, t(30)));
    assert_eq!(s.theme_id.as_deref(), Some("iris"));
    assert!(s.theme_review.is_none());
}

#[test]
fn restore_and_reset_are_undoable_and_close_a_review() {
    let mut s = person_on_grove();
    let mut id = ids();
    let review = apply_agent_write(
        &mut s,
        write(Some(theme("warm", 0)), Some(docked())),
        t(0),
        &mut id,
    );
    apply_person_action(
        &mut s,
        AppearanceThemeAction::Keep {
            generation: review.generation,
            save_as: None,
        },
        t(1),
        &mut id,
    )
    .unwrap();
    // Reset: the confirmed warm + docked look goes into history first.
    assert_eq!(
        apply_person_action(&mut s, AppearanceThemeAction::ResetToDefault, t(2), &mut id),
        Ok(true)
    );
    assert_eq!(
        (
            s.theme_id.clone(),
            s.environment_theme.clone(),
            s.layout.clone()
        ),
        (None, None, None)
    );
    let warm = s.theme_history[0].clone();
    assert_eq!(warm.layout, Some(docked()));
    // Restore it: default goes into history, warm comes back.
    assert_eq!(
        apply_person_action(
            &mut s,
            AppearanceThemeAction::Restore {
                snapshot_id: warm.id.clone()
            },
            t(3),
            &mut id
        ),
        Ok(true)
    );
    assert_eq!(s.theme_id.as_deref(), Some("warm"));
    assert_eq!(s.layout, Some(docked()));
    assert!(s.theme_history.iter().any(|snap| snap.theme_id.is_none()));
    assert_eq!(
        apply_person_action(
            &mut s,
            AppearanceThemeAction::Restore {
                snapshot_id: "nope".into()
            },
            t(4),
            &mut id
        ),
        Err(ThemeActionError::UnknownSnapshot)
    );
    // Reset during a review: no unconfirmed look enters history.
    let before = s.theme_history.len();
    apply_agent_write(&mut s, write(Some(theme("loud", 5)), None), t(5), &mut id);
    apply_person_action(&mut s, AppearanceThemeAction::ResetToDefault, t(6), &mut id).unwrap();
    assert!(s.theme_review.is_none());
    assert_eq!(
        s.theme_history.len(),
        before + 1,
        "only the baseline was added"
    );
    assert!(
        s.theme_history
            .iter()
            .all(|snap| snap.theme_id.as_deref() != Some("loud"))
    );
}

#[test]
fn history_keeps_the_last_ten() {
    let mut s = ClientAppearanceSettings::default();
    let mut id = ids();
    for n in 0..14 {
        let review = apply_agent_write(
            &mut s,
            write(Some(theme(&format!("t{n}"), n)), None),
            t(n * 100),
            &mut id,
        );
        apply_person_action(
            &mut s,
            AppearanceThemeAction::Keep {
                generation: review.generation,
                save_as: None,
            },
            t(n * 100 + 1),
            &mut id,
        )
        .unwrap();
    }
    assert_eq!(s.theme_history.len(), MAX_THEME_HISTORY);
    assert_eq!(s.theme_history[0].theme_id.as_deref(), Some("t12"));
}

#[test]
fn save_as_needs_a_theme_and_a_person_choice_closes_the_review() {
    let mut s = person_on_grove();
    let mut id = ids();
    let review = apply_agent_write(&mut s, write(None, Some(docked())), t(0), &mut id);
    assert_eq!(
        s.theme_id.as_deref(),
        Some("grove"),
        "a layout-only write keeps the palette"
    );
    let keep = AppearanceThemeAction::Keep {
        generation: review.generation,
        save_as: Some(AppearanceThemeSaveAs {
            id: "custom-x".into(),
            label: "X".into(),
        }),
    };
    assert_eq!(
        apply_person_action(&mut s, keep, t(1), &mut id),
        Err(ThemeActionError::NothingToSave)
    );
    close_review_for_person_choice(&mut s);
    assert!(!settle_expired(&mut s, t(60)));
    assert_eq!(s.layout, Some(docked()));
}

#[test]
fn an_unparseable_deadline_counts_as_expired() {
    let mut s = person_on_grove();
    let mut id = ids();
    apply_agent_write(&mut s, write(Some(theme("warm", 0)), None), t(0), &mut id);
    s.theme_review.as_mut().unwrap().expires_at = "later".into();
    assert!(settle_expired(&mut s, t(1)));
    assert_eq!(s.theme_id.as_deref(), Some("grove"));
}

#[test]
fn retry_delay_backs_off_and_caps() {
    assert_eq!(retry_delay(1), Duration::seconds(1));
    assert_eq!(retry_delay(2), Duration::seconds(2));
    assert_eq!(retry_delay(6), Duration::seconds(32));
    assert_eq!(retry_delay(7), Duration::seconds(60));
    assert_eq!(retry_delay(500), Duration::seconds(60));
}

#[tokio::test(start_paused = true)]
async fn the_timer_keeps_retrying_a_failing_revert_until_it_lands() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let calls = std::sync::Arc::new(AtomicU32::new(0));
    let seen = calls.clone();
    // The disk refuses 20 writes in a row, then recovers: the review must still be reverted.
    let settle = move || {
        let n = seen.fetch_add(1, Ordering::SeqCst) + 1;
        if n <= 20 {
            Err("disk unavailable".to_owned())
        } else {
            Ok(None)
        }
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(24 * 3600),
        run_review_timer(Utc::now(), settle),
    )
    .await
    .expect("the timer finished once the revert landed");
    assert_eq!(calls.load(Ordering::SeqCst), 21);
}
