use std::path::{Path, PathBuf};

use super::*;

#[tokio::test]
async fn a_spawned_task_and_another_thread_do_not_have_the_mark() {
    assert!(!is_from_own_device());
    run_as_own_device(async {
        assert!(is_from_own_device());
        let spawned = tokio::spawn(async { is_from_own_device() });
        assert!(!spawned.await.unwrap());
        let thread = tokio::task::spawn_blocking(is_from_own_device);
        assert!(!thread.await.unwrap());
        assert!(is_from_own_device(), "it is still there after a wait");
    })
    .await;
    assert!(!is_from_own_device());
}

#[tokio::test]
async fn a_sender_carries_the_mark_to_another_thread_and_makes_none() {
    async fn elsewhere(sender: Sender) -> (bool, bool) {
        let work = move || (sender.run(is_from_own_device), is_from_own_device());
        tokio::task::spawn_blocking(work).await.unwrap()
    }
    assert_eq!(elsewhere(Sender::of_this_task()).await, (false, false));
    let sender = run_as_own_device(async { Sender::of_this_task() }).await;
    assert_eq!(elsewhere(sender).await, (true, false));
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            out.push(path);
        }
    }
}

/// Whoever sets the mark says that a person on their own device sent the command. Nobody but the socket knows that. Files
/// of tests may set it. They are told by their names, so a test in another file counts as a caller too.
#[test]
fn only_the_socket_sets_the_mark() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for one in std::fs::read_dir(crates).unwrap().flatten() {
        sources(&one.path().join("src"), &mut files);
    }
    let is_test = |path: &Path| {
        let name = path.file_name().unwrap().to_string_lossy();
        let in_folder = path.components().any(|part| part.as_os_str() == "tests");
        in_folder || name == "tests.rs" || name.ends_with("_tests.rs")
    };
    let names_it = |path: &Path| {
        let text = std::fs::read_to_string(path).unwrap();
        let mut code = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"));
        code.any(|line| line.contains("run_as_own_device"))
    };
    let mut places: Vec<String> = (files.iter())
        .filter(|path| !is_test(path) && names_it(path))
        .map(|path| {
            path.strip_prefix(crates)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    places.sort();
    let expected = [
        // The list of public names, and the function itself.
        "goat2-engine-api/src/vault_fence/mod.rs",
        "goat2-engine-api/src/vault_fence/own_device.rs",
        "goat2-host-ws/src/ws/connection.rs",
    ];
    assert_eq!(places, expected);
}
