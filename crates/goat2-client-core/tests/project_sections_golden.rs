//! Shared vectors with desktop: `apps/web/src/sidebar/projectSectionsGolden.test.ts` runs the same file through the
//! functions of the sidebar.

use goat2_client_core::domains::conversation_find::parse_iso8601_timestamp_ms;
use goat2_client_core::domains::project_sections::{
    ProjectSectionKind, SectionCheckout, SectionMachine, SectionProject, SectionRepository,
    SectionRepositoryOrigin, SectionThread, project_sections,
};
use goat2_client_core::domains::thread_groups::ThreadOrder;
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    machines: Vec<Machine>,
    projects: Vec<Project>,
    threads: Vec<Thread>,
    expected: Vec<Expected>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Machine {
    node_id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    node_id: Option<String>,
    id: String,
    title: String,
    #[serde(default)]
    has_custom_title: bool,
    workspace_root: String,
    repository_identity: Option<Repository>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository {
    canonical_key: String,
    display_name: Option<String>,
    name: Option<String>,
    root_path: Option<String>,
    origin: Option<Origin>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Origin {
    canonical_key: String,
    display_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    node_id: Option<String>,
    project_id: Option<String>,
    workspace_root: Option<String>,
    cwd: String,
    worktree_path: Option<String>,
    checkout: Option<Checkout>,
    repository_key: Option<String>,
    root_commit_sha: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    snoozed: bool,
    created_at: Option<String>,
    updated_at: String,
    latest_user_message_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Checkout {
    main_root: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Expected {
    project_order: String,
    thread_order: String,
    sections: Vec<Section>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Section {
    key: String,
    kind: String,
    label: String,
    machine_name: Option<String>,
    path_hint: Option<String>,
    projects: Vec<ProjectRef>,
    threads: Vec<String>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectRef {
    node_id: Option<String>,
    id: String,
}

fn project(project: Project) -> SectionProject {
    SectionProject {
        node_id: project.node_id,
        id: project.id,
        title: project.title,
        has_custom_title: project.has_custom_title,
        workspace_root: project.workspace_root,
        repository: project.repository_identity.map(|of| SectionRepository {
            canonical_key: of.canonical_key,
            display_name: of.display_name,
            name: of.name,
            root_path: of.root_path,
            origin: of.origin.map(|origin| SectionRepositoryOrigin {
                canonical_key: origin.canonical_key,
                display_name: origin.display_name,
            }),
        }),
        created_ms: parse_iso8601_timestamp_ms(&project.created_at),
        updated_ms: parse_iso8601_timestamp_ms(&project.updated_at),
    }
}

fn thread(thread: Thread) -> SectionThread {
    let ms = |time: Option<String>| time.as_deref().and_then(parse_iso8601_timestamp_ms);
    SectionThread {
        id: thread.id,
        node_id: thread.node_id,
        project_id: thread.project_id,
        workspace_root: thread.workspace_root,
        cwd: thread.cwd,
        worktree_path: thread.worktree_path,
        checkout: match thread.checkout {
            None => SectionCheckout::NotReported,
            Some(checkout) => checkout.main_root.map_or(
                SectionCheckout::OutsideRepository,
                SectionCheckout::MainRoot,
            ),
        },
        repository_key: thread.repository_key,
        root_commit_sha: thread.root_commit_sha,
        is_pinned: thread.pinned,
        is_snoozed: thread.snoozed,
        created_ms: ms(thread.created_at),
        updated_ms: ms(Some(thread.updated_at)),
        latest_user_message_ms: ms(thread.latest_user_message_at),
    }
}

fn order(name: &str) -> ThreadOrder {
    match name {
        "updated_at" => ThreadOrder::LastActivity,
        "created_at" => ThreadOrder::Created,
        _ => panic!("order {name}"),
    }
}

#[test]
fn threads_are_listed_by_project_as_on_desktop() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("fixtures/project-sections.json")).expect("vectors");
    assert!(vectors.cases.len() > 40);
    for case in vectors.cases {
        let projects: Vec<SectionProject> = case.projects.into_iter().map(project).collect();
        let threads: Vec<SectionThread> = case.threads.into_iter().map(thread).collect();
        let machines: Vec<SectionMachine> = case
            .machines
            .into_iter()
            .map(|machine| SectionMachine {
                node_id: machine.node_id,
                name: machine.name,
            })
            .collect();
        assert_eq!(case.expected.len(), 3, "{}", case.name);
        for expected in case.expected {
            let sections: Vec<Section> = project_sections(
                &projects,
                &threads,
                &machines,
                order(&expected.project_order),
                order(&expected.thread_order),
            )
            .into_iter()
            .map(|section| Section {
                key: section.key,
                kind: match section.kind {
                    ProjectSectionKind::Project => "project",
                    ProjectSectionKind::Folder => "folder",
                    ProjectSectionKind::NoProject => "noProject",
                }
                .to_owned(),
                label: section.label,
                machine_name: section.machine_name,
                path_hint: section.path_hint,
                projects: section
                    .projects
                    .into_iter()
                    .map(|at| ProjectRef {
                        node_id: projects[at].node_id.clone(),
                        id: projects[at].id.clone(),
                    })
                    .collect(),
                threads: section
                    .threads
                    .into_iter()
                    .map(|at| threads[at].id.clone())
                    .collect(),
            })
            .collect();
            assert_eq!(
                sections, expected.sections,
                "{}: projects by {}, threads by {}",
                case.name, expected.project_order, expected.thread_order
            );
        }
    }
}
