use super::*;

fn project(node: Option<&str>, id: &str, root: &str) -> SectionProject {
    SectionProject {
        node_id: node.map(str::to_owned),
        id: id.to_owned(),
        title: id.to_owned(),
        workspace_root: root.to_owned(),
        created_ms: Some(1),
        updated_ms: Some(1),
        ..SectionProject::default()
    }
}

fn linked(id: &str, project: Option<&str>, cwd: &str) -> SectionThread {
    SectionThread {
        id: id.to_owned(),
        node_id: Some("b".to_owned()),
        project_id: project.map(str::to_owned),
        cwd: cwd.to_owned(),
        updated_ms: Some(5),
        ..SectionThread::default()
    }
}

fn listed(projects: &[SectionProject], threads: &[SectionThread]) -> Vec<(String, Vec<usize>)> {
    let order = ThreadOrder::LastActivity;
    project_sections(projects, threads, &[], order, order)
        .into_iter()
        .map(|section| (section.key, section.threads))
        .collect()
}

/// The web has no projects of linked machines, so the vectors cannot say this. The counts of a machine's groups are by
/// project id, so a thread must be in the section of its own project.
#[test]
fn a_known_project_of_a_linked_machine_keeps_its_threads() {
    let projects = [
        project(None, "mine", "/w/app"),
        project(Some("b"), "theirs", "/srv/app"),
        project(Some("b"), "tool", "/srv/tool"),
    ];
    let threads = [
        linked("same-folder-name", Some("theirs"), "/srv/app"),
        linked("moved-away", Some("tool"), "/tmp/elsewhere"),
        linked("no-project", None, "/srv/tool"),
    ];
    assert_eq!(
        listed(&projects, &threads),
        [
            ("b:/srv/app".to_owned(), vec![0]),
            ("b:/srv/tool".to_owned(), vec![1, 2]),
            ("goat2-local:/w/app".to_owned(), vec![]),
        ]
    );
}

#[test]
fn a_thread_without_any_time_places_its_project_last() {
    let mut threads = [linked("timeless", Some("a"), "/srv/a")];
    threads[0].updated_ms = None;
    let projects = [
        project(Some("b"), "a", "/srv/a"),
        project(Some("b"), "z", "/srv/z"),
    ];
    let keys: Vec<String> = listed(&projects, &threads)
        .into_iter()
        .map(|(key, _)| key)
        .collect();
    assert_eq!(keys, ["b:/srv/z", "b:/srv/a"]);
}

#[test]
fn a_letter_with_many_accents_sorts_after_the_same_letter_with_fewer() {
    // The first accent leaves the 32 bits of its letter at the fifth one.
    let stacked: Vec<NameKey> = (0..40)
        .map(|more| NameKey::new(&format!("a\u{30f}{}", "\u{301}".repeat(more))))
        .collect();
    assert!(stacked.is_sorted());
    assert!(stacked[0] < stacked[4]);
    assert!(NameKey::new(&"\u{36f}".repeat(40)) < NameKey::new("a"));
    let name = format!("a{}", "\u{36f}".repeat(40));
    let projects = [project(None, &name, "/w/a")];
    assert_eq!(listed(&projects, &[]).len(), 1);
}

#[test]
fn paths_of_any_length_and_letters_are_read() {
    let odd = [
        "",
        "/",
        "\\",
        "C:",
        "C:\\",
        "\\\\host",
        "한글",
        "/w/가나다라마바사아.git",
        "é--0123456789ab",
        "--0123456789ab.git",
        "/w/한--0123456789ab.git",
        "-0123456789abcdef",
        "~/",
        "//",
        "worktrees/a/b",
    ];
    for path in odd {
        let projects = [project(None, path, path)];
        let mut threads = [linked("a", None, path), linked("b", Some(path), path)];
        threads[1].node_id = None;
        let count: usize = listed(&projects, &threads)
            .iter()
            .map(|(_, threads)| threads.len())
            .sum();
        assert_eq!(count, 2, "{path}");
    }
}
