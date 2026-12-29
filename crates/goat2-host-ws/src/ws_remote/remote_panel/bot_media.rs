//! Peer `ui_asset_open` (`workspace_asset_url`) minting, including the narrow workspaceless
//! Bot/Worker thread-referenced media exception (#6968).

use goat2_contracts::{CommandError, ThreadId, ThreadKind};
use goat2_host_core::core::Host;
use goat2_host_ports::ws::remote_panel::validate::{self, WorkspaceAccess};

use crate::api::{Reason, command_error};

/// Resolves the absolute/home media path for a peer `ui_asset_open` request against a
/// workspaceless non-`User` (Bot/Worker) thread (#6968).
///
/// Direct absolute or `~/` paths are passed straight through; relative paths are ONLY
/// reconstructed when `cwd` lexically matches the thread's own `resolved_cwd()` (because Web,
/// Desktop, iOS, and Android clients strip `effectiveThreadCwd(card)`—typically `$HOME`—from
/// inline image paths beneath it) and `relative_path` has no `..`, control chars, or root prefix.
/// The caller always enforces `mint_thread_referenced_media_file` on the resulting path, so only
/// media explicitly named in that thread's own assistant or tool output can ever be served.
fn resolve_workspaceless_peer_media_path(
    card: &goat2_contracts::ThreadCard,
    cwd: &str,
    relative_path: &str,
) -> Option<String> {
    let trimmed = relative_path.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    if goat2_host_assets::assets::is_absolute_or_home_media_path(trimmed) {
        return Some(trimmed.to_owned());
    }
    if trimmed.starts_with(['/', '\\'])
        || std::path::Path::new(trimmed).is_absolute()
        || trimmed.split(['/', '\\']).any(|segment| segment == "..")
    {
        return None;
    }
    let thread_cwd =
        goat2_host_assets::files::thread_refs::lexical_absolute(card.resolved_cwd(), None)?;
    let requested_cwd = goat2_host_assets::files::thread_refs::lexical_absolute(cwd, None)?;
    if requested_cwd != thread_cwd {
        return None;
    }
    thread_cwd.join(trimmed).to_str().map(str::to_owned)
}

/// The owner side of a person's `workspace_asset_url` for one of this host's threads from another
/// machine (H3): the thread and its workspace are checked as for any peer panel read, then the file
/// is resolved and minted with the Files viewer's asset rules.
///
/// Narrow exception (#6968): workspaceless Bot/Worker threads (`kind != ThreadKind::User &&
/// workspace.is_none()`) are refused by `validate_peer_card_cwd` (which stays strict for remote
/// file reads, terminals, and Git), so they may mint ONLY media explicitly named in that thread's
/// own assistant or tool output via `mint_thread_referenced_media_file`. For every thread, a media file that
/// another thread keeps is minted only when this thread's output names that file.
pub(crate) async fn mint_peer_workspace_asset(
    host: &Host,
    thread_id: &ThreadId,
    cwd: &str,
    relative_path: String,
) -> Result<goat2_contracts::mcp_app::AssetUrl, CommandError> {
    let card = host
        .store()
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "no such thread"))?;
    let assets = host.asset_service().clone();
    let thread_id = thread_id.clone();

    if card.kind != ThreadKind::User && card.workspace.is_none() {
        let requested = resolve_workspaceless_peer_media_path(&card, cwd, &relative_path)
            .ok_or_else(|| {
                crate::files::file_io::FileFailure::WorkspacePathOutsideRoot.to_command_error()
            })?;
        return tokio::task::spawn_blocking(move || {
            assets
                .mint_thread_referenced_media_file(&requested, &thread_id)
                .map_err(|failure| Box::new(failure.to_command_error()))
        })
        .await
        .map_err(|e| command_error(Reason::Internal, e.to_string()))?
        .map_err(|error| *error);
    }

    let ws = validate::validate_peer_card_cwd(&card, Some(cwd), WorkspaceAccess::Read)
        .await?
        .ok_or_else(|| command_error(Reason::NotAvailable, "Thread has no workspace folder."))?;
    let canonical = ws.canonical_cwd;
    tokio::task::spawn_blocking(move || {
        assets
            .mint_peer_workspace_asset(&canonical, &relative_path, &thread_id)
            .map_err(|failure| Box::new(failure.to_command_error()))
    })
    .await
    .map_err(|e| command_error(Reason::Internal, e.to_string()))?
    .map_err(|error| *error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspaceless_peer_media_path_resolution_rules() {
        const CARD_TEMPLATE: &str =
            include_str!("../../../../goat2-contracts/tests/fixtures/thread_card/example.json");
        let mut card: goat2_contracts::ThreadCard = serde_json::from_str(CARD_TEMPLATE).unwrap();
        card.id = ThreadId::new("bot-1");
        card.kind = ThreadKind::Bot;
        card.workspace = None;
        card.engine.cwd = "/Users/me".into();

        // Absolute and home-relative paths always pass through directly regardless of cwd.
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/other", "/Users/me/shot.png").as_deref(),
            Some("/Users/me/shot.png")
        );
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/other", "~/shot.png").as_deref(),
            Some("~/shot.png")
        );
        // Client-stripped relative path reconstructs ONLY when cwd matches card.resolved_cwd().
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/Users/me", "some-folder/shot.png")
                .as_deref(),
            Some("/Users/me/some-folder/shot.png")
        );
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/Users/me/", "some-folder/shot.png")
                .as_deref(),
            Some("/Users/me/some-folder/shot.png")
        );
        // Mismatched cwd, traversal, control chars, or empty thread cwd MUST return None.
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/tmp", "some-folder/shot.png"),
            None
        );
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/Users/me", "../etc/passwd"),
            None
        );
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/Users/me", "a/\0b.png"),
            None
        );
        card.engine.cwd.clear();
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/Users/me", "some-folder/shot.png"),
            None
        );
        assert_eq!(
            resolve_workspaceless_peer_media_path(&card, "/Users/me", "/Users/me/shot.png")
                .as_deref(),
            Some("/Users/me/shot.png")
        );
    }
}
