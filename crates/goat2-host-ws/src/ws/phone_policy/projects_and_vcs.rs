use super::*;

pub(super) fn branch_checkpoint_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        // A rewind that restores files (here or on another machine) also needs `filesystem:write`, and the
        // owning machine applies only the plan hash it previewed. Another machine's thread needs an owner phone.
        ClientFrame::RewindBranch {
            restore_checkpoint_turn: Some(_),
            ..
        } => PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "filesystem:write"]),
        ClientFrame::RewindBranch {
            machine: Some(_), ..
        }
        | ClientFrame::SwitchBranch {
            machine: Some(_), ..
        } => PhoneFramePolicy::OwnerScopes(&["orchestration:operate"]),
        // The dry run reads changed paths and their diff and writes nothing: the plan a file-bearing rewind
        // names. Applying a restore alone and undoing one stay desktop-only.
        ClientFrame::CheckpointRestore { dry_run: true, .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "filesystem:read"])
        }
        ClientFrame::RewindBranch {
            machine: None,
            restore_checkpoint_turn: None,
            ..
        }
        | ClientFrame::SwitchBranch { machine: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:operate")
        }
        ClientFrame::CheckpointRestore { dry_run: false, .. } => PhoneFramePolicy::LocalUiOnly,
        _ => PhoneFramePolicy::LocalUiOnly,
    }
}

pub(super) fn update_project_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        // A project script edit sets commands this machine runs: `settings:write` beside operate, as GOAT 1 gates
        // script settings (`requiredScopesForServerSettingsPatch`, contracts auth.ts). Task folder members (their own
        // scripts) and project secrets (what scripts get read into their environment, P15-PR5) are the same kind of
        // edit. Edits that leave all three alone need only operate.
        ClientFrame::UpdateProject {
            scripts: Some(_), ..
        }
        | ClientFrame::UpdateProject {
            member_roots: Some(_),
            ..
        }
        | ClientFrame::UpdateProject {
            secrets: Some(_), ..
        } => PhoneFramePolicy::Scopes(PROJECT_SCRIPT_EDIT_SCOPES),
        ClientFrame::UpdateProject { .. } => PhoneFramePolicy::Scope("orchestration:operate"),
        _ => PhoneFramePolicy::LocalUiOnly,
    }
}

pub(super) fn directory_and_create_project_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        // Add project (lane RP): on the phone's own host as before; on another machine of the fleet
        // (`machine: Some(_)`) desktop-only, as a phone reaches every machine itself (1-hop) and never
        // pivots through a host to another.
        ClientFrame::BrowseDirectory { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("filesystem:read")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        ClientFrame::CreateProject {
            machine, scripts, ..
        } => {
            if machine.is_some() {
                PhoneFramePolicy::LocalUiOnly
            } else if scripts.is_some() {
                // Any scripts value, `[]` included, is a script save (it can revoke setup-script
                // approvals for the root), as GOAT 1 `requiredScopesForProjectMutation` gates it.
                PhoneFramePolicy::Scopes(PROJECT_SCRIPT_EDIT_SCOPES)
            } else {
                PhoneFramePolicy::Scope("orchestration:operate")
            }
        }
        // New folder in a browsed folder: a write on the phone's own host, desktop-only elsewhere.
        ClientFrame::CreateDirectory { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("filesystem:write")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        ClientFrame::OpenProjectFolder { machine, .. } => {
            if machine.is_none() {
                PhoneFramePolicy::Scope("orchestration:operate")
            } else {
                PhoneFramePolicy::LocalUiOnly
            }
        }
        _ => PhoneFramePolicy::LocalUiOnly,
    }
}
