//! What an agent can prepare in folders that are not the running host's own, before or after the host started. None of it
//! may show a hidden folder or stop later sessions.

use std::os::unix::fs::symlink;

use super::tests::Home;
use super::*;

fn shown(plan: &FencePlan) -> Vec<&Path> {
    (plan.mounts.iter())
        .filter_map(|step| match step {
            FenceMount::Show { path, .. } | FenceMount::Link { path, .. } => Some(&**path),
            _ => None,
        })
        .collect()
}

/// `plant` runs before the host starts and, in a second home, after it.
fn both_ways(plant: impl Fn(&Home), check: impl Fn(&Home, Result<FencePlan, FenceRefusal>, bool)) {
    for early in [true, false] {
        let home = Home::new();
        let data = home.dir(".goat2");
        home.dir(".goat2/worktrees");
        home.file(".goat2/secrets/a");
        home.file(".goat2/claude-home/threads/x");
        home.file(".goat2/claude-home/skills/x");
        if early {
            plant(&home);
        }
        let policy = home.policy(&data);
        if !early {
            plant(&home);
        }
        check(&home, home.plan(&policy), early);
    }
}

#[test]
fn a_data_folder_name_that_leads_into_another_data_folder_shows_nothing() {
    for target in [".goat2/claude-home", ".goat2/secrets", ".goat2/worktrees"] {
        both_ways(
            |home| symlink(home.path.join(target), home.path.join(".goat2-release")).unwrap(),
            |home, plan, early| {
                let plan = plan.unwrap();
                assert_eq!(
                    shown(&plan),
                    [home.path.join(".goat2/worktrees")],
                    "{target} {early}"
                );
                let link = home.path.join(".goat2-release");
                assert!(plan.denied.contains(&link), "{target} {early}");
                assert!(plan.mounts.contains(&FenceMount::Hide {
                    path: link,
                    kind: HiddenKind::Link
                }));
            },
        );
    }
}

#[test]
fn a_data_folder_name_that_leads_above_the_own_folder_hides_only_itself() {
    let home = Home::new();
    let own = home.dir("disk/goat");
    symlink(&own, home.path.join(".goat2")).unwrap();
    symlink(home.path.join("disk"), home.path.join(".goat2-release")).unwrap();
    let policy = home.policy(&home.path.join(".goat2"));
    let plan = home.plan(&policy).unwrap();
    assert!(!plan.mounts.contains(&FenceMount::Cover {
        path: home.path.join("disk")
    }));
    assert!(plan.mounts.contains(&FenceMount::Cover { path: own }));
}

#[test]
fn the_own_folder_may_not_lead_into_another_data_folder() {
    let home = Home::new();
    home.dir(".goat2-dev/claude-home");
    symlink(".goat2-dev/claude-home", home.path.join(".goat2")).unwrap();
    let refusal = home
        .plan(&home.policy(&home.path.join(".goat2")))
        .unwrap_err();
    assert!(refusal.detail.contains("another data folder"), "{refusal}");
}

#[test]
fn nothing_planted_in_another_data_folder_stops_a_session() {
    type Plant = (&'static str, fn(&Home));
    let plants: [Plant; 10] = [
        ("a file for a visible folder", |home| {
            home.file(".goat2-release/worktrees");
        }),
        ("a visible folder that is a secret one", |home| {
            let release = home.dir(".goat2-release");
            symlink(home.path.join(".goat2/secrets"), release.join("worktrees")).unwrap();
        }),
        ("a read-only folder that is the home folder", |home| {
            let release = home.dir(".goat2-release");
            symlink(&home.path, release.join("skills")).unwrap();
        }),
        ("a link in a circle", |home| {
            let release = home.dir(".goat2-release");
            symlink("projects", release.join("projects")).unwrap();
        }),
        ("a secret that leads nowhere", |home| {
            symlink("nowhere", home.dir(".goat2-release").join("secrets")).unwrap();
        }),
        ("a secret that is a visible folder", |home| {
            let release = home.dir(".goat2-release");
            symlink(home.path.join(".goat2/worktrees"), release.join("keys")).unwrap();
        }),
        ("a secret that is the home folder", |home| {
            symlink(&home.path, home.dir(".goat2-release").join("keys")).unwrap();
        }),
        ("a secret that is a system folder", |home| {
            symlink("/usr", home.dir(".goat2-release").join("keys")).unwrap();
        }),
        ("a secret with a second name", |home| {
            let file = home.file(".goat2-release/secrets/a");
            std::fs::hard_link(file, home.path.join("second")).unwrap();
        }),
        ("a secret in a visible place", |home| {
            let secrets = home.dir(".goat2-release/secrets");
            symlink(home.file("project/file"), secrets.join("a")).unwrap();
        }),
    ];
    for (what, plant) in plants {
        both_ways(plant, |home, plan, early| {
            let plan = plan.unwrap_or_else(|refusal| panic!("{what}, early {early}: {refusal}"));
            assert_eq!(shown(&plan), [home.path.join(".goat2/worktrees")], "{what}");
            for still_there in [home.path.clone(), "/usr".into()] {
                assert!(!plan.denied.contains(&still_there), "{what}");
                assert!(!plan.hidden.iter().any(|hidden| hidden.path == still_there));
            }
            let covered = FenceMount::Cover {
                path: home.path.join(".goat2-release"),
            };
            assert!(plan.mounts.contains(&covered), "{what}");
        });
    }
}

#[test]
fn the_same_in_the_own_folder_still_refuses() {
    let home = Home::new();
    let data = home.dir(".goat2");
    symlink("/usr", data.join("keys")).unwrap();
    home.plan(&home.policy(&data)).unwrap_err();
    std::fs::remove_file(data.join("keys")).unwrap();
    let file = home.file(".goat2/secrets/a");
    std::fs::hard_link(file, home.path.join("second")).unwrap();
    let refusal = home.plan(&home.policy(&data)).unwrap_err();
    assert_eq!(refusal.reason, FenceUnavailable::HardLinkedSecret);
}
