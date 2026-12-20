import Foundation

/// Settings > Project overview calls gated behind `BootstrapCutoverGate`.
extension CutoverGatedGoatCoreClient {
    public func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot {
        try await ensureCutoverAllowed(operation: "loading project overview")
        return try await underlying.loadProjectOverviewSnapshot()
    }

    public func updateProjectOverviewMember(
        environmentID: String,
        projectID: String,
        update: SettingsProjectOverviewMemberUpdate
    ) async throws {
        try await ensureCutoverAllowed(operation: "updating project")
        try await underlying.updateProjectOverviewMember(
            environmentID: environmentID,
            projectID: projectID,
            update: update
        )
    }

    public func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws {
        try await ensureCutoverAllowed(operation: "removing project")
        try await underlying.deleteProjectOverviewMember(
            environmentID: environmentID,
            projectID: projectID,
            force: force
        )
    }

    public func loadProjectOverviewActionsFile(environmentID: String, workspaceRoot: String) async throws -> SettingsProjectFileResult {
        try await ensureCutoverAllowed(operation: "loading repository actions")
        return try await underlying.loadProjectOverviewActionsFile(
            environmentID: environmentID,
            workspaceRoot: workspaceRoot
        )
    }

    public func updateProjectOverviewActions(
        environmentID: String,
        projectID: String,
        change: SettingsProjectOverviewActionChange
    ) async throws {
        try await ensureCutoverAllowed(operation: "updating project actions")
        try await underlying.updateProjectOverviewActions(
            environmentID: environmentID,
            projectID: projectID,
            change: change
        )
    }

    public func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws {
        try await ensureCutoverAllowed(operation: "clearing composer drafts")
        try await underlying.clearProjectOverviewComposerDrafts(
            environmentID: environmentID,
            projectID: projectID
        )
    }
}
