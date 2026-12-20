import Foundation

/// Forwards `GoatCoreProjectOverviewCalling` through `DeferredLiveGoatCoreClient` with zero
/// pre-cutover SQLite/Keychain I/O (`canLoadProjectOverview` reads `resolvedClientIfReady()` only).
extension DeferredLiveGoatCoreClient {
    var canLoadProjectOverview: Bool {
        resolvedClientIfReady()?.canLoadProjectOverview ?? false
    }

    func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot {
        try await resolveForPenPairing().loadProjectOverviewSnapshot()
    }

    func updateProjectOverviewMember(
        environmentID: String,
        projectID: String,
        update: SettingsProjectOverviewMemberUpdate
    ) async throws {
        try await resolveForPenPairing().updateProjectOverviewMember(
            environmentID: environmentID,
            projectID: projectID,
            update: update
        )
    }

    func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws {
        try await resolveForPenPairing().deleteProjectOverviewMember(
            environmentID: environmentID,
            projectID: projectID,
            force: force
        )
    }

    func loadProjectOverviewActionsFile(environmentID: String, workspaceRoot: String) async throws -> SettingsProjectFileResult {
        try await resolveForPenPairing().loadProjectOverviewActionsFile(
            environmentID: environmentID,
            workspaceRoot: workspaceRoot
        )
    }

    func updateProjectOverviewActions(
        environmentID: String,
        projectID: String,
        change: SettingsProjectOverviewActionChange
    ) async throws {
        try await resolveForPenPairing().updateProjectOverviewActions(
            environmentID: environmentID,
            projectID: projectID,
            change: change
        )
    }

    func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws {
        try await resolveForPenPairing().clearProjectOverviewComposerDrafts(
            environmentID: environmentID,
            projectID: projectID
        )
    }
}
