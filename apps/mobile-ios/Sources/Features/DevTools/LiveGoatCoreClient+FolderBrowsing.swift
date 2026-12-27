import Foundation

/// Live `ProjectFolderBrowsingClient` backed by canonical `browse_directory` and `create_directory` RPCs.
public final class LiveProjectFolderBrowsingClient: ProjectFolderBrowsingClient, @unchecked Sendable {
    private let client: any GoatCoreClientProtocol

    public init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    public func browse(environmentID: String, partialPath: String) async throws -> ProjectFolderListing {
        let live = try await mobileLiveClient(client)
        let envID = try live.resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw: String?
        do {
            raw = try await live.performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "browse_directory",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["partialPath": partialPath]),
                clientRequestID: UUID().uuidString
            )
        } catch let refusal as LiveStructuredRPCError {
            // The host's own reason for a missing folder (browse.rs) is RN's `pathMissing` flag.
            let isMissing = refusal.reason == "path_missing"
            throw ProjectFolderBrowseFailure(
                failure: isMissing ? "read_directory_failed" : refusal.reason, pathMissing: isMissing, message: refusal.message
            )
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["directoryBrowse"] as? [String: Any]) ?? root
        let parentPath = (container["parentPath"] as? String) ?? partialPath
        let rawEntries = (container["entries"] as? [[String: Any]]) ?? []
        let entries: [ProjectFolderBrowseEntry] = rawEntries.compactMap { row in
            guard let name = row["name"] as? String,
                  let fullPath = (row["fullPath"] as? String) ?? (row["path"] as? String),
                  !name.isEmpty, !fullPath.isEmpty else { return nil }
            return ProjectFolderBrowseEntry(name: name, fullPath: fullPath)
        }
        return ProjectFolderListing(parentPath: parentPath, entries: entries)
    }

    public func createFolder(environmentID: String, parentPath: String, name: String) async throws -> String {
        let live = try await mobileLiveClient(client)
        let envID = try live.resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        let raw: String?
        do {
            raw = try await live.performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "create_directory",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["parentPath": parentPath, "name": name]),
                clientRequestID: UUID().uuidString
            )
        } catch let refusal as LiveStructuredRPCError {
            throw ProjectFolderHostRefusal(reason: refusal.reason, message: refusal.message)
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let container = (root["directoryCreated"] as? [String: Any]) ?? root
        if let fullPath = container["fullPath"] as? String, !fullPath.isEmpty {
            return splitAbsolutePath(fullPath)?.segments.last ?? name
        }
        return name
    }
}

/// Async wrapper exposing `LiveProjectsManagerClient` through `CutoverGatedGoatCoreClient` and
/// `DeferredLiveGoatCoreClient` without eagerly resolving SQLite/Keychain during route registration.
final class DeferredLiveProjectsManagerClient: ProjectsManagerClient, @unchecked Sendable {
    private let client: any GoatCoreClientProtocol

    init(client: any GoatCoreClientProtocol) {
        self.client = client
    }

    private func resolve() async throws -> LiveProjectsManagerClient {
        LiveProjectsManagerClient(client: try await mobileLiveClient(client))
    }

    func loadProjects() async throws -> [ManagedProjectGroup] { try await resolve().loadProjects() }
    func loadEnvironments() async throws -> [AddProjectEnvironment] { try await resolve().loadEnvironments() }
    func setPinned(groupID: String, pinned: Bool) async throws { try await resolve().setPinned(groupID: groupID, pinned: pinned) }
    func setArchived(groupID: String, archived: Bool) async throws { try await resolve().setArchived(groupID: groupID, archived: archived) }
    func rename(groupID: String, title: String) async throws { try await resolve().rename(groupID: groupID, title: title) }
    func remove(groupID: String) async throws { try await resolve().remove(groupID: groupID) }
    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws { try await resolve().removeMembers(groupID: groupID, members: members) }
    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws { try await resolve().setThreadEnvMode(groupID: groupID, mode: mode) }
    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws { try await resolve().setSubmoduleMode(groupID: groupID, mode: mode) }
    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup { try await resolve().addLocalProject(environmentID: environmentID, path: path) }
    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation { try await resolve().createNewProject(environmentID: environmentID, name: name) }
    func newProjectPublishTargets(environmentID: String) async throws -> [NewProjectPublishTarget] { try await resolve().newProjectPublishTargets(environmentID: environmentID) }
    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws { try await resolve().publishRepository(environmentID: environmentID, cwd: cwd, providerID: providerID, repository: repository) }
    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? {
        guard let live = try? await resolve() else { return nil }
        return await live.waitForProject(environmentID: environmentID, projectID: projectID, timeoutMs: timeoutMs)
    }
    func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String {
        try await resolve().startProjectClone(environmentID: environmentID, projectID: projectID, title: title, remoteURL: remoteURL, destinationPath: destinationPath)
    }
    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef {
        try await resolve().lookupRepository(environmentID: environmentID, providerID: providerID, query: query)
    }
    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup {
        try await resolve().cloneRepository(environmentID: environmentID, remoteURL: remoteURL, destinationPath: destinationPath)
    }
}
