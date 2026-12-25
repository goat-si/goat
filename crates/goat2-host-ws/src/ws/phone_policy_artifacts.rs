//! The artifact frames a paired phone may send (split out of `phone_policy.rs`).

use super::*;

/// The policy of one artifact frame; every other frame stays local.
pub(super) fn artifact_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    match frame {
        // Durable artifacts (ART-UX, Build 19 Hub-pivoted alignment):
        // - Local reads stay open to orchestration:read (including read-only TemporaryWeb);
        // - Hub-pivoted (`machine: Some(_)`) reads & safe mutations require an Owner pairing holding
        //   the corresponding scope (`OwnerScopes`), keeping TemporaryWeb strictly local-only;
        // - ArtifactCreate requires Owner + orchestration:operate; ArtifactPromote reads from a
        //   thread workspace into the artifact store and requires Owner + orchestration:operate +
        //   filesystem:read; ArtifactSaveToWorkspace writes host disk directly and stays LocalUiOnly.
        ClientFrame::SubscribeArtifacts { machine: None, .. }
        | ClientFrame::ArtifactList { machine: None, .. }
        | ClientFrame::ArtifactGet { machine: None, .. }
        | ClientFrame::ArtifactQuery { machine: None, .. }
        | ClientFrame::ArtifactFacets { machine: None, .. }
        | ClientFrame::ArtifactPreviews { machine: None, .. }
        | ClientFrame::ArtifactReadText { machine: None, .. }
        | ClientFrame::ArtifactRenderOpen { machine: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:read")
        }
        ClientFrame::SubscribeArtifacts {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactList {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactGet {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactQuery {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactFacets {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactPreviews {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactReadText {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactRenderOpen {
            machine: Some(_), ..
        } => PhoneFramePolicy::OwnerScopes(&["orchestration:read"]),
        // Publishing is a person's at this machine (docs/design/artifacts-publish.md section 5).
        ClientFrame::ArtifactSaveToWorkspace { .. } | ClientFrame::ArtifactShare { .. } => {
            PhoneFramePolicy::LocalUiOnly
        }
        ClientFrame::ArtifactSetPinned { machine: None, .. }
        | ClientFrame::ArtifactDelete { machine: None, .. }
        | ClientFrame::ArtifactSetArchived { machine: None, .. }
        | ClientFrame::ArtifactSetPurpose { machine: None, .. }
        | ClientFrame::ArtifactMarkOpened { machine: None, .. }
        | ClientFrame::ArtifactRename { machine: None, .. }
        | ClientFrame::ArtifactRestore { machine: None, .. }
        | ClientFrame::ArtifactUpdate { machine: None, .. }
        | ClientFrame::ArtifactSetStarred { machine: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:operate")
        }
        ClientFrame::ArtifactSetPinned {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactDelete {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactSetArchived {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactSetPurpose {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactMarkOpened {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactRename {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactRestore {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactUpdate {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactSetStarred {
            machine: Some(_), ..
        }
        | ClientFrame::ArtifactCreate { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate"])
        }
        ClientFrame::ArtifactPromote { .. } => {
            PhoneFramePolicy::OwnerScopes(&["orchestration:operate", "filesystem:read"])
        }
        _ => PhoneFramePolicy::LocalUiOnly,
    }
}
