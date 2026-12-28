//! UniFFI facade for the thread list by project (`goat2_client_core::domains::project_sections`): the sections of the web
//! sidebar's projects view.

use goat2_client_core::domains::project_sections as core;

use crate::thread_list_ffi::FfiThreadOrder;

/// The repository of a project, field by field as in its `repositoryIdentity`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSectionRepository {
    pub canonical_key: String,
    pub display_name: Option<String>,
    pub name: Option<String>,
    pub root_path: Option<String>,
    pub origin: Option<FfiSectionRepositoryOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSectionRepositoryOrigin {
    pub canonical_key: String,
    pub display_name: Option<String>,
}

/// A project of the paired host or of a linked machine. Leave archived and deleted projects out.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSectionProject {
    /// None for the paired host.
    pub node_id: Option<String>,
    pub id: String,
    pub title: String,
    pub has_custom_title: bool,
    pub workspace_root: String,
    pub repository: Option<FfiSectionRepository>,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
}

/// `checkout` of a card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSectionCheckout {
    /// The card has none.
    NotReported,
    /// It has one without a `mainRoot`.
    OutsideRepository,
    MainRoot {
        path: String,
    },
}

/// A thread with a row in the main list. Leave archived threads, side chats, subagents and threads of a bot out.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSectionThread {
    /// Unique in the list. The sections name the thread by it.
    pub id: String,
    /// None for the paired host.
    pub node_id: Option<String>,
    pub project_id: Option<String>,
    /// `workspace.root` of the card.
    pub workspace_root: Option<String>,
    /// `engine.cwd` of the card.
    pub cwd: String,
    /// `workspace.worktreePath` of the card.
    pub worktree_path: Option<String>,
    pub checkout: FfiSectionCheckout,
    pub repository_key: Option<String>,
    pub root_commit_sha: Option<String>,
    /// In no section. Pinned threads have their own place above the projects.
    pub is_pinned: bool,
    /// In no section either, but it still counts for the place of its project. So pass snoozed threads too.
    pub is_snoozed: bool,
    pub created_ms: Option<i64>,
    pub updated_ms: Option<i64>,
    /// `latestUserMessageAt` of the card. It places the project under last activity, the threads go by `updated_ms`.
    pub latest_user_message_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSectionMachine {
    pub node_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiProjectSectionKind {
    /// One or more projects of one repository or folder.
    Project,
    /// Threads in a folder or repository of no known project.
    Folder,
    /// Threads outside every project. The app writes its label.
    NoProject,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSectionProjectRef {
    /// None for the paired host.
    pub node_id: Option<String>,
    pub project_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectSection {
    /// The web's key. The key of a folder can change once its machine reports the repository.
    pub key: String,
    pub kind: FfiProjectSectionKind,
    /// Empty for `NoProject`.
    pub label: String,
    /// The linked machine of a folder. None for the paired host and for a repository on several machines.
    pub machine_name: Option<String>,
    /// Shown beside the label of folders that have the same one.
    pub path_hint: Option<String>,
    /// Empty for `Folder` and `NoProject`.
    pub projects: Vec<FfiSectionProjectRef>,
    pub thread_ids: Vec<String>,
}

/// The sections of the thread list in order: projects from the newest, then folders by name, then threads without a
/// project. A project without a listed thread has a section too.
///
/// The web has a setting for each order, both `LastActivity` unless the person changes them.
#[uniffi::export]
pub fn project_sections(
    projects: Vec<FfiSectionProject>,
    threads: Vec<FfiSectionThread>,
    machines: Vec<FfiSectionMachine>,
    project_order: FfiThreadOrder,
    thread_order: FfiThreadOrder,
) -> Vec<FfiProjectSection> {
    let projects: Vec<core::SectionProject> = projects.into_iter().map(Into::into).collect();
    let threads: Vec<core::SectionThread> = threads.into_iter().map(Into::into).collect();
    let machines: Vec<core::SectionMachine> = machines
        .into_iter()
        .map(|machine| core::SectionMachine {
            node_id: machine.node_id,
            name: machine.name,
        })
        .collect();
    let sections = core::project_sections(
        &projects,
        &threads,
        &machines,
        project_order.into(),
        thread_order.into(),
    );
    sections
        .into_iter()
        .map(|section| FfiProjectSection {
            key: section.key,
            kind: match section.kind {
                core::ProjectSectionKind::Project => FfiProjectSectionKind::Project,
                core::ProjectSectionKind::Folder => FfiProjectSectionKind::Folder,
                core::ProjectSectionKind::NoProject => FfiProjectSectionKind::NoProject,
            },
            label: section.label,
            machine_name: section.machine_name,
            path_hint: section.path_hint,
            projects: section
                .projects
                .into_iter()
                .map(|at| FfiSectionProjectRef {
                    node_id: projects[at].node_id.clone(),
                    project_id: projects[at].id.clone(),
                })
                .collect(),
            thread_ids: section
                .threads
                .into_iter()
                .map(|at| threads[at].id.clone())
                .collect(),
        })
        .collect()
}

impl From<FfiSectionProject> for core::SectionProject {
    fn from(project: FfiSectionProject) -> Self {
        Self {
            node_id: project.node_id,
            id: project.id,
            title: project.title,
            has_custom_title: project.has_custom_title,
            workspace_root: project.workspace_root,
            repository: project.repository.map(|of| core::SectionRepository {
                canonical_key: of.canonical_key,
                display_name: of.display_name,
                name: of.name,
                root_path: of.root_path,
                origin: of.origin.map(|origin| core::SectionRepositoryOrigin {
                    canonical_key: origin.canonical_key,
                    display_name: origin.display_name,
                }),
            }),
            created_ms: project.created_ms,
            updated_ms: project.updated_ms,
        }
    }
}

impl From<FfiSectionThread> for core::SectionThread {
    fn from(thread: FfiSectionThread) -> Self {
        Self {
            id: thread.id,
            node_id: thread.node_id,
            project_id: thread.project_id,
            workspace_root: thread.workspace_root,
            cwd: thread.cwd,
            worktree_path: thread.worktree_path,
            checkout: match thread.checkout {
                FfiSectionCheckout::NotReported => core::SectionCheckout::NotReported,
                FfiSectionCheckout::OutsideRepository => core::SectionCheckout::OutsideRepository,
                FfiSectionCheckout::MainRoot { path } => core::SectionCheckout::MainRoot(path),
            },
            repository_key: thread.repository_key,
            root_commit_sha: thread.root_commit_sha,
            is_pinned: thread.is_pinned,
            is_snoozed: thread.is_snoozed,
            created_ms: thread.created_ms,
            updated_ms: thread.updated_ms,
            latest_user_message_ms: thread.latest_user_message_ms,
        }
    }
}
