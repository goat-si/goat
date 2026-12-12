//! Multi-repo task folders (P15-PR5): resolving a project's member folders, what each member
//! inherits, and the project secrets a process started in one of them gets on this machine.
//!
//! The primary member is always the project's `workspaceRoot`, so a project upgraded to a task folder
//! keeps its threads, worktrees and worktree leases exactly where they were. A member inherits the
//! project's scripts and secrets; its own script (by id) or secret (by key) and its own password
//! manager options win.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_contracts::{
    MAX_TASK_FOLDER_MEMBERS, Project, ProjectId, ProjectScript, ProjectSecrets, ProjectText,
    TaskFolderMember, TaskFolderMemberInput,
};
use goat2_host_secrets::{
    ProjectSecretCheck, ProjectSecretEnv, ProjectSecretsNotReady, ReferenceReader,
    check_project_secrets, resolve_project_env, validate_project_secrets,
};

use super::paths;
use super::service::ProjectsError;

/// Longest member id and label.
const MAX_MEMBER_ID: usize = 24;
const MAX_MEMBER_LABEL: usize = 128;

fn invalid(project_id: &ProjectId, detail: impl Into<String>) -> ProjectsError {
    ProjectsError::Invalid {
        project_id: project_id.clone(),
        detail: detail.into(),
    }
}

/// A member id: 1-24 of `[a-z0-9-]`, a letter or digit first.
pub fn is_member_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_MEMBER_ID
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn folder_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(path)
        .to_owned()
}

/// An id made from the folder's name, not yet taken.
fn derived_id(path: &str, taken: &HashSet<String>) -> String {
    let mut base = super::named::new_project_folder_name(&folder_name(path));
    base.truncate(MAX_MEMBER_ID - 3);
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        base = "member".to_owned();
    }
    if !taken.contains(&base) {
        return base;
    }
    let mut n = 2;
    loop {
        let id = format!("{base}-{n}");
        if !taken.contains(&id) {
            return id;
        }
        n += 1;
    }
}

fn is_git(path: &str) -> bool {
    Path::new(path).join(".git").exists()
}

/// The members a task folder will have. `inputs` replace `current`; an empty list makes the project
/// a single folder again. Each path is resolved with `normalize` (the workspace root rules: real path,
/// existing folder); a folder listed twice is refused. A folder that already was a member keeps its id
/// and label unless the input gives new ones. The member at `root` (the project's next workspace
/// root) is the primary one; when no input names it, it is added first.
pub fn resolve_members(
    project_id: &ProjectId,
    inputs: &[TaskFolderMemberInput],
    current: &[TaskFolderMember],
    root: &str,
    normalize: impl Fn(&str) -> Result<String, ProjectsError>,
) -> Result<Vec<TaskFolderMember>, ProjectsError> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    if inputs.len() > MAX_TASK_FOLDER_MEMBERS {
        return Err(invalid(
            project_id,
            format!("A task folder has at most {MAX_TASK_FOLDER_MEMBERS} members."),
        ));
    }
    if inputs
        .iter()
        .filter(|input| input.primary == Some(true))
        .count()
        > 1
    {
        return Err(invalid(project_id, "Only one member can be primary."));
    }
    let mut members: Vec<TaskFolderMember> = Vec::with_capacity(inputs.len() + 1);
    let mut explicit_ids = HashSet::new();
    for input in inputs {
        if let Some(id) = &input.id {
            if !is_member_id(id) {
                return Err(invalid(
                    project_id,
                    format!(
                        "Member ids are 1-{MAX_MEMBER_ID} lowercase letters, digits or hyphens, a letter or digit first."
                    ),
                ));
            }
            if !explicit_ids.insert(id.clone()) {
                return Err(invalid(
                    project_id,
                    format!("The member id {id} is used twice."),
                ));
            }
        }
    }
    for input in inputs {
        let path = normalize(input.path.as_str()).map_err(|err| {
            invalid(
                project_id,
                format!("Task folder member {}: {err}", input.path.as_str()),
            )
        })?;
        if members.iter().any(|m| paths::same_folder(&m.path, &path)) {
            return Err(invalid(
                project_id,
                format!("The folder {path} is listed twice."),
            ));
        }
        let primary = paths::same_folder(&path, root);
        if input.primary == Some(true) && !primary {
            return Err(invalid(
                project_id,
                format!(
                    "The primary member is the project's folder ({root}); change workspaceRoot to make another folder primary."
                ),
            ));
        }
        let before = current.iter().find(|m| paths::same_folder(&m.path, &path));
        let label = match (&input.label, before) {
            (Some(label), _) => label.as_str().to_owned(),
            (None, Some(before)) => before.label.clone(),
            (None, None) => folder_name(&path),
        };
        if label.chars().count() > MAX_MEMBER_LABEL {
            return Err(invalid(
                project_id,
                format!("Member labels are at most {MAX_MEMBER_LABEL} characters."),
            ));
        }
        members.push(TaskFolderMember {
            id: input.id.clone().unwrap_or_default(),
            // The primary member names the root exactly as the project stores it.
            path: if primary {
                root.to_owned()
            } else {
                path.clone()
            },
            label,
            is_git: is_git(&path),
            primary,
            // An override left out of the input stays as it was; an empty one ends it.
            scripts: (input.scripts.clone())
                .or_else(|| before.and_then(|b| b.scripts.clone()))
                .filter(|own| !own.is_empty()),
            secrets: (input.secrets.clone())
                .or_else(|| before.and_then(|b| b.secrets.clone()))
                .filter(|own| !own.is_empty()),
        });
    }
    if !members.iter().any(|m| m.primary) {
        let before = current.iter().find(|m| m.primary);
        members.insert(
            0,
            TaskFolderMember {
                id: String::new(),
                path: root.to_owned(),
                label: before.map_or_else(|| folder_name(root), |m| m.label.clone()),
                is_git: is_git(root),
                primary: true,
                scripts: before.and_then(|m| m.scripts.clone()),
                secrets: before.and_then(|m| m.secrets.clone()),
            },
        );
    }
    if members.len() > MAX_TASK_FOLDER_MEMBERS {
        return Err(invalid(
            project_id,
            format!(
                "A task folder has at most {MAX_TASK_FOLDER_MEMBERS} members, its own folder included."
            ),
        ));
    }
    // Ids last: explicit ones first, then a former member's, then one from the folder's name.
    let mut taken = explicit_ids;
    for member in &mut members {
        if !member.id.is_empty() {
            continue;
        }
        if let Some(before) = current
            .iter()
            .find(|m| paths::same_folder(&m.path, &member.path))
            .filter(|before| !taken.contains(&before.id))
        {
            member.id = before.id.clone();
        } else {
            member.id = derived_id(&member.path, &taken);
        }
        taken.insert(member.id.clone());
    }
    Ok(members)
}

/// What a member's processes run with: the project's scripts and secrets with the member's own on top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberConfig {
    pub scripts: Vec<ProjectScript>,
    pub secrets: Option<ProjectSecrets>,
}

/// Project secrets with a member's on top: its bindings replace the project's of the same key, its
/// options the project's. `None` when neither has any.
pub fn merged_secrets(
    project: Option<&ProjectSecrets>,
    member: Option<&ProjectSecrets>,
) -> Option<ProjectSecrets> {
    let (base, over) = match (project, member) {
        (None, None) => return None,
        (Some(only), None) | (None, Some(only)) => return Some(only.clone()),
        (Some(base), Some(over)) => (base, over),
    };
    let mut env = base.env.clone();
    for binding in &over.env {
        match env
            .iter_mut()
            .find(|b| b.key.eq_ignore_ascii_case(&binding.key))
        {
            Some(inherited) => *inherited = binding.clone(),
            None => env.push(binding.clone()),
        }
    }
    Some(ProjectSecrets {
        env,
        aws_profile: over
            .aws_profile
            .clone()
            .or_else(|| base.aws_profile.clone()),
        one_password_account: (over.one_password_account.clone())
            .or_else(|| base.one_password_account.clone()),
        one_password_vault: (over.one_password_vault.clone())
            .or_else(|| base.one_password_vault.clone()),
    })
}

/// The member's configuration (the project's own for `None` or a member without overrides).
pub fn effective_config(project: &Project, member: Option<&TaskFolderMember>) -> MemberConfig {
    let mut scripts = project.scripts.clone();
    if let Some(own) = member.and_then(|m| m.scripts.as_ref()) {
        for script in own {
            match scripts.iter_mut().find(|s| s.id == script.id) {
                Some(inherited) => *inherited = script.clone(),
                None => scripts.push(script.clone()),
            }
        }
    }
    MemberConfig {
        scripts,
        secrets: merged_secrets(
            project.secrets.as_ref(),
            member.and_then(|m| m.secrets.as_ref()),
        ),
    }
}

/// A folder whose member cannot be told: resolving its path failed for a reason other than a part that does not
/// exist yet (a folder this user cannot read, a symlink loop, a dangling symlink). Its process gets nothing
/// member-specific, the primary's included: the folder may lie in another member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnresolvedMemberFolder {
    pub path: String,
    pub reason: String,
}

impl std::fmt::Display for UnresolvedMemberFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Cannot tell which task folder member {} is in ({}).",
            self.path, self.reason
        )
    }
}

impl std::error::Error for UnresolvedMemberFolder {}

/// The real path of `path`: resolved as far as it exists, then the parts that do not exist yet as written. Only a
/// part that is not there at all is stepped over; any other failure, or a dangling symlink, is the answer.
fn resolve_folder(path: &Path) -> std::io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut missing: Vec<OsString> = Vec::new();
    let mut cursor = absolute.as_path();
    loop {
        match std::fs::canonicalize(cursor) {
            Ok(real) => {
                let mut resolved = goat2_engine_api::verbatim::plain_path(&real).into_owned();
                for part in missing.iter().rev() {
                    resolved.push(part);
                }
                return Ok(resolved);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // A symlink whose target is missing still names a place: where it would lead is unknown.
                if std::fs::symlink_metadata(cursor).is_ok() {
                    return Err(std::io::Error::other("a symlink on the path leads nowhere"));
                }
                let (Some(parent), Some(name)) = (cursor.parent(), cursor.file_name()) else {
                    return Err(err);
                };
                missing.push(name.to_owned());
                cursor = parent;
            }
            Err(err) => return Err(err),
        }
    }
}

/// Whether the stored member folder `member` holds the real path `folder`: `Some(true)` when the ancestor of `folder`
/// at the member's depth names the same folder (on a case-insensitive volume, also in other letter case),
/// `Some(false)` when it is another folder, and `None` when that cannot be told: the two differ only in letter case
/// and one of them is not on disk to compare, where a case-insensitive volume would make them one folder.
fn member_holds(member: &str, folder: &Path) -> Option<bool> {
    let plain = goat2_engine_api::verbatim::plain_path(Path::new(member));
    let depth = plain.components().count();
    let Some(ancestor) = (folder.ancestors()).find(|a| a.components().count() == depth) else {
        return Some(false);
    };
    let spelled = ancestor.to_string_lossy();
    if paths::same_folder(&spelled, member) {
        return Some(true);
    }
    let case_only = spelled.to_lowercase() == plain.to_string_lossy().to_lowercase();
    (!case_only || (ancestor.exists() && plain.exists())).then_some(false)
}

fn member_depth(member: &TaskFolderMember) -> usize {
    goat2_engine_api::verbatim::plain_path(Path::new(&member.path))
        .components()
        .count()
}

/// The member a folder belongs to: the deepest member whose folder holds `path`, else the primary
/// member (a worktree lives outside every member and is the primary's). `None` for a single-folder
/// project. A folder that cannot be resolved has no member at all (#5662): its secrets and scripts would be a guess.
pub fn member_for_path<'a>(
    project: &'a Project,
    path: &Path,
) -> Result<Option<&'a TaskFolderMember>, UnresolvedMemberFolder> {
    if project.member_roots.is_empty() {
        return Ok(None);
    }
    // Member paths are real paths; so is the folder compared with them (a symlinked cwd, a folder not created yet).
    let unresolved = |reason: String| UnresolvedMemberFolder {
        path: path.display().to_string(),
        reason,
    };
    let folder = resolve_folder(path).map_err(|err| unresolved(err.to_string()))?;
    let mut holding: Option<&TaskFolderMember> = None;
    let mut unknown: Option<&TaskFolderMember> = None;
    for member in &project.member_roots {
        let slot = match member_holds(&member.path, &folder) {
            Some(true) => &mut holding,
            Some(false) => continue,
            None => &mut unknown,
        };
        if slot.is_none_or(|kept| member_depth(member) > member_depth(kept)) {
            *slot = Some(member);
        }
    }
    // The deepest member decides: one that might hold the folder but cannot be checked decides nothing (#5662).
    if let Some(member) = unknown
        && holding.is_none_or(|kept| member_depth(member) > member_depth(kept))
    {
        return Err(unresolved(format!(
            "it may be in member {} in other letter case, and one of the two is not on disk to compare",
            member.id
        )));
    }
    Ok(holding.or_else(|| project.member_roots.iter().find(|m| m.primary)))
}

/// The scripts and secrets of the member `path` belongs to, with what it inherits; an error when that member cannot be
/// told (#5662), so nothing member-specific, the primary's included, runs there.
pub fn member_config(
    project: &Project,
    path: &Path,
) -> Result<MemberConfig, UnresolvedMemberFolder> {
    Ok(effective_config(project, member_for_path(project, path)?))
}

/// [member_config] for work that is skipped when the member cannot be told: None, with a warning naming the folder.
pub fn member_config_or_warn(project: &Project, path: &Path) -> Option<MemberConfig> {
    member_config(project, path)
        .inspect_err(|err| tracing::warn!(reason = %err, "task folder work skipped"))
        .ok()
}

/// Why a process starting in a folder gets no project secrets.
#[derive(Debug)]
pub enum ProcessSecretsError {
    /// Its member cannot be told, so no member's secrets go to it.
    UnresolvedFolder(UnresolvedMemberFolder),
    /// A secret it needs could not be read on this machine.
    NotReady(ProjectSecretsNotReady),
}

impl std::fmt::Display for ProcessSecretsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnresolvedFolder(err) => err.fmt(f),
            Self::NotReady(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for ProcessSecretsError {}

/// Why `project`'s secrets (and every member's, with what it inherits) cannot be stored.
pub fn validate_secrets(project: &Project) -> Result<(), String> {
    if let Some(secrets) = &project.secrets {
        validate_project_secrets(secrets)?;
    }
    for member in &project.member_roots {
        if member.secrets.is_some() {
            let merged = effective_config(project, Some(member))
                .secrets
                .unwrap_or_default();
            validate_project_secrets(&merged).map_err(|e| format!("Member {}: {e}", member.id))?;
        }
    }
    Ok(())
}

/// The secrets of a process starting in `cwd` for `project`: its member's configuration, read on
/// this machine within the process-start budget. No secrets, no reads.
pub async fn secret_env_for(
    project: &Project,
    cwd: &Path,
    reader: &dyn ReferenceReader,
) -> Result<ProjectSecretEnv, ProcessSecretsError> {
    let member = member_for_path(project, cwd).map_err(ProcessSecretsError::UnresolvedFolder)?;
    match effective_config(project, member).secrets {
        Some(secrets) => resolve_project_env(reader, &secrets)
            .await
            .map_err(ProcessSecretsError::NotReady),
        None => Ok(ProjectSecretEnv::default()),
    }
}

/// One project as another machine sees it: every free text that could carry a token (title, folders,
/// labels, script names and commands, secret references) passes `redact`. A project text the
/// redaction leaves empty becomes `[REDACTED]`. The project itself is always sent.
pub fn redact_project_texts(mut project: Project, redact: impl Fn(&str) -> String) -> Project {
    let text = |value: &ProjectText| -> ProjectText {
        let redacted = redact(value.as_str());
        if redacted == value.as_str() {
            return value.clone();
        }
        ProjectText::parse(&redacted).unwrap_or_else(|_| {
            ProjectText::parse("[REDACTED]").expect("the redaction marker is a valid project text")
        })
    };
    let scripts = |scripts: &mut Vec<ProjectScript>| {
        for script in scripts {
            script.name = text(&script.name);
            script.command = text(&script.command);
        }
    };
    let secrets = |secrets: &mut ProjectSecrets| {
        for binding in &mut secrets.env {
            binding.reference = redact(&binding.reference);
        }
    };
    project.title = text(&project.title);
    project.workspace_root = text(&project.workspace_root);
    scripts(&mut project.scripts);
    if let Some(own) = project.secrets.as_mut() {
        secrets(own);
    }
    for member in &mut project.member_roots {
        member.path = redact(&member.path);
        member.label = redact(&member.label);
        if let Some(own) = member.scripts.as_mut() {
            scripts(own);
        }
        if let Some(own) = member.secrets.as_mut() {
            secrets(own);
        }
    }
    project
}

/// CheckProjectSecrets: whether each secret of `project` (or of the member `member_id`, with what it
/// inherits) can be read on this machine now. Per key only the key, source, status and a redacted
/// reason; never a value.
pub async fn check_secrets(
    project: &Project,
    member_id: Option<&str>,
    reader: &dyn ReferenceReader,
) -> Result<Vec<ProjectSecretCheck>, ProjectsError> {
    let member = match member_id {
        None => None,
        Some(id) => Some(
            project
                .member_roots
                .iter()
                .find(|m| m.id == id)
                .ok_or_else(|| invalid(&project.id, format!("The project has no member {id}.")))?,
        ),
    };
    Ok(match effective_config(project, member).secrets {
        Some(secrets) => check_project_secrets(reader, &secrets).await,
        None => Vec::new(),
    })
}
