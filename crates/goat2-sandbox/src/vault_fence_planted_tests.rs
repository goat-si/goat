//! What an agent can prepare in folders that are not the running host's own, before or after the host started. None of it
//! may show a hidden folder or stop later sessions.

use std::os::unix::fs::{PermissionsExt, symlink};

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

/// The second name macOS has for everything on its data volume. `canonicalize` keeps it.
#[cfg(target_os = "macos")]
fn on_data_volume(path: &Path) -> PathBuf {
    let other = Path::new("/System/Volumes/Data").join(path.strip_prefix("/").unwrap());
    assert_eq!(std::fs::canonicalize(&other).unwrap(), other);
    other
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

#[cfg(target_os = "macos")]
#[test]
fn the_data_volume_name_of_another_data_folder_shows_nothing_either() {
    for target in [".goat2/claude-home", ".goat2/secrets", ".goat2/worktrees"] {
        both_ways(
            |home| {
                let target = on_data_volume(&home.path.join(target));
                symlink(target, home.path.join(".goat2-release")).unwrap();
            },
            |home, plan, early| {
                let plan = plan.unwrap();
                let worktrees = [home.path.join(".goat2/worktrees")];
                assert_eq!(shown(&plan), worktrees, "{target} {early}");
                assert!(plan.mounts.contains(&FenceMount::Hide {
                    path: home.path.join(".goat2-release"),
                    kind: HiddenKind::Link
                }));
            },
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn the_data_volume_name_of_the_home_folder_is_the_home_folder() {
    let above = |home: &Home, path: &Path| {
        home.path.starts_with(path) || on_data_volume(&home.path).starts_with(path)
    };
    for (link, whole_volume) in [
        (".goat2-release", false),
        (".goat2-release", true),
        (".goat2-release/skills", false),
        (".goat2-release/skills", true),
    ] {
        both_ways(
            |home| {
                let link = home.path.join(link);
                std::fs::create_dir_all(link.parent().unwrap()).unwrap();
                let target = if whole_volume {
                    "/System/Volumes/Data".into()
                } else {
                    on_data_volume(&home.path)
                };
                symlink(target, link).unwrap();
            },
            |home, plan, early| {
                for step in &plan.unwrap().mounts {
                    if let FenceMount::Cover { path }
                    | FenceMount::Protect { path }
                    | FenceMount::Hide { path, .. } = step
                    {
                        assert!(!above(home, path), "{link} {early} {step:?}");
                    }
                }
            },
        );
    }
}

#[test]
fn an_unreadable_data_folder_stops_no_session() {
    let set_mode = |home: &Home, mode| {
        let folder = home.path.join(".goat2-release");
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    both_ways(
        |home| {
            home.file(".goat2-release/secrets/a");
            set_mode(home, 0);
        },
        |home, plan, early| {
            // The temporary folder could not be removed otherwise.
            set_mode(home, 0o700);
            let plan = plan.unwrap_or_else(|refusal| panic!("early {early}: {refusal}"));
            assert_eq!(shown(&plan), [home.path.join(".goat2/worktrees")]);
            assert!(plan.mounts.contains(&FenceMount::Cover {
                path: home.path.join(".goat2-release")
            }));
        },
    );
}

#[test]
fn a_link_in_another_data_folder_keeps_the_own_folders_writable() {
    both_ways(
        |home| {
            let release = home.dir(".goat2-release");
            symlink(home.path.join(".goat2/worktrees"), release.join("skills")).unwrap();
        },
        |home, plan, early| {
            let worktrees = FenceMount::Show {
                path: home.path.join(".goat2/worktrees"),
                read_only: false,
                create: true,
            };
            assert!(plan.unwrap().mounts.contains(&worktrees), "{early}");
        },
    );
    // The own folder is a link to another disk.
    for target in ["disk", "disk/worktrees", "disk/worktrees/w1"] {
        let home = Home::new();
        let data = home.dir(".goat2");
        home.dir("disk/worktrees/w1");
        symlink(home.path.join("disk/worktrees"), data.join("worktrees")).unwrap();
        let release = home.dir(".goat2-release");
        symlink(home.path.join(target), release.join("skills")).unwrap();
        let plan = home.plan(&home.policy(&data)).unwrap();
        assert!(
            !plan.protects(&home.path.join("disk/worktrees/w1/file")),
            "{target}"
        );
        assert_eq!(shown(&plan), [data.join("worktrees")], "{target}");
    }
}
