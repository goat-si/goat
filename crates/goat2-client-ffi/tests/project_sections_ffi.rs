//! The thread list by project through the FFI. The rule itself is held to the web by goat2-client-core's
//! project_sections_golden.

use goat2_client_ffi::{
    FfiProjectSectionKind, FfiSectionCheckout, FfiSectionMachine, FfiSectionProject,
    FfiSectionProjectRef, FfiSectionRepository, FfiSectionRepositoryOrigin, FfiSectionThread,
    FfiThreadOrder, project_sections,
};

fn project(node: Option<&str>, id: &str, root: &str) -> FfiSectionProject {
    FfiSectionProject {
        node_id: node.map(str::to_owned),
        id: id.to_owned(),
        title: id.to_owned(),
        has_custom_title: false,
        workspace_root: root.to_owned(),
        repository: None,
        created_ms: Some(1),
        updated_ms: Some(1),
    }
}

fn thread(
    id: &str,
    node: Option<&str>,
    project: Option<&str>,
    updated_ms: i64,
) -> FfiSectionThread {
    FfiSectionThread {
        id: id.to_owned(),
        node_id: node.map(str::to_owned),
        project_id: project.map(str::to_owned),
        workspace_root: None,
        cwd: "~".to_owned(),
        worktree_path: None,
        checkout: FfiSectionCheckout::NotReported,
        repository_key: None,
        root_commit_sha: None,
        is_pinned: false,
        is_snoozed: false,
        created_ms: Some(-updated_ms),
        updated_ms: Some(updated_ms),
        latest_user_message_ms: None,
    }
}

#[test]
fn threads_come_back_by_project_with_every_field() {
    let mut fork = project(None, "tool", "/w/tool");
    fork.repository = Some(FfiSectionRepository {
        canonical_key: "example.com/me/tool".to_owned(),
        display_name: Some("me/tool".to_owned()),
        name: Some("tool".to_owned()),
        root_path: Some("/w/tool".to_owned()),
        origin: Some(FfiSectionRepositoryOrigin {
            canonical_key: "example.com/them/tool".to_owned(),
            display_name: Some("them/tool".to_owned()),
        }),
    });
    let mut folder = thread("folder", Some("b"), None, 3);
    folder.checkout = FfiSectionCheckout::MainRoot {
        path: "/srv/other".to_owned(),
    };
    let mut linked = thread("linked", Some("b"), None, 6);
    linked.repository_key = Some("example.com/them/tool".to_owned());
    let mut outside = thread("outside", None, None, 4);
    outside.cwd = "/tmp/x".to_owned();
    outside.checkout = FfiSectionCheckout::OutsideRepository;
    let mut pinned = thread("pinned", None, Some("tool"), 99);
    pinned.is_pinned = true;
    let mut snoozed = thread("snoozed", None, Some("empty"), 50);
    snoozed.is_snoozed = true;
    let threads = vec![
        thread("old", None, Some("tool"), 5),
        folder,
        linked,
        outside,
        pinned,
        snoozed,
    ];
    let projects = vec![fork, project(None, "empty", "/w/empty")];
    let machines = vec![FfiSectionMachine {
        node_id: "b".to_owned(),
        name: "Studio".to_owned(),
    }];

    let sections = project_sections(
        projects,
        threads,
        machines,
        FfiThreadOrder::LastActivity,
        FfiThreadOrder::Created,
    );
    let shown: Vec<_> = sections
        .iter()
        .map(|section| {
            (
                section.key.as_str(),
                section.kind,
                section.label.as_str(),
                section.machine_name.as_deref(),
                section
                    .thread_ids
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    use FfiProjectSectionKind::{Folder, NoProject, Project};
    assert_eq!(
        shown,
        [
            ("goat2-local:/w/empty", Project, "empty", None, vec![]),
            (
                "example.com/them/tool",
                Project,
                "tool",
                None,
                vec!["old", "linked"]
            ),
            (
                "folder:@b:/srv/other",
                Folder,
                "other",
                Some("Studio"),
                vec!["folder"]
            ),
            ("folder:none", NoProject, "", None, vec!["outside"]),
        ]
    );
    assert_eq!(
        sections[1].projects,
        [FfiSectionProjectRef {
            node_id: None,
            project_id: "tool".to_owned(),
        }]
    );
}
