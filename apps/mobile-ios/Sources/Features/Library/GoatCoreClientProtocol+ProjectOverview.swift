import Foundation

/// Settings > Project overview host calls (Settings lane). GoatCoreClientProtocol inherits it.
public protocol GoatCoreProjectOverviewCalling: Sendable {
    func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot
    func updateProjectOverviewMember(
        environmentID: String,
        projectID: String,
        update: SettingsProjectOverviewMemberUpdate
    ) async throws
    func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws
    func loadProjectOverviewActionsFile(environmentID: String, workspaceRoot: String) async throws -> SettingsProjectFileResult
    func updateProjectOverviewActions(
        environmentID: String,
        projectID: String,
        change: SettingsProjectOverviewActionChange
    ) async throws
    func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws
}

public extension GoatCoreProjectOverviewCalling {
    func loadProjectOverviewSnapshot() async throws -> SettingsProjectOverviewSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadProjectOverviewSnapshot")
    }

    func updateProjectOverviewMember(
        environmentID: String,
        projectID: String,
        update: SettingsProjectOverviewMemberUpdate
    ) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateProjectOverviewMember")
    }

    func deleteProjectOverviewMember(environmentID: String, projectID: String, force: Bool) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "deleteProjectOverviewMember")
    }

    func loadProjectOverviewActionsFile(environmentID: String, workspaceRoot: String) async throws -> SettingsProjectFileResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadProjectOverviewActionsFile")
    }

    func updateProjectOverviewActions(
        environmentID: String,
        projectID: String,
        change: SettingsProjectOverviewActionChange
    ) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateProjectOverviewActions")
    }

    func clearProjectOverviewComposerDrafts(environmentID: String, projectID: String) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "clearProjectOverviewComposerDrafts")
    }
}
