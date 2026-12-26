import Foundation

/// Live `ProjectsManagerClient` backed by `LiveGoatCoreClient` canonical `goat2-contracts`
/// project frames (`create_project`, `update_project`, `delete_project`, `clone_project`,
/// `publish_repository`) and `HostFrame::Projects` cache.
final class LiveProjectsManagerClient: ProjectsManagerClient, @unchecked Sendable {
    private weak var client: LiveGoatCoreClient?

    init(client: LiveGoatCoreClient) {
        self.client = client
    }

    private func requireClient() throws -> LiveGoatCoreClient {
        guard let client else {
            throw GoatCoreError.coreBindingNotAttached(operation: "ProjectsManagerClient")
        }
        return client
    }

    func loadProjects() async throws -> [ManagedProjectGroup] {
        let core = try requireClient()
        let projects = core.frames.catalog.liveProjects()
        return projects.map { Self.makeGroup(from: $0, core: core) }
    }

    func loadEnvironments() async throws -> [AddProjectEnvironment] {
        let core = try requireClient()
        return core.lock.withLock {
            core.machineOrder.compactMap { envID -> AddProjectEnvironment? in
                guard let rec = core.pairedMachines[envID] else { return nil }
                let connected = core.socketIDByEnv[envID] != nil
                let label = core.frames.hostLabel(for: envID) ?? rec.displayName
                var environment = AddProjectEnvironment(
                    id: envID,
                    label: label,
                    isConnected: connected,
                    displayURL: rec.hostAddress.isEmpty ? nil : rec.hostAddress,
                    isWindows: false,
                    newProjectsRoot: nil,
                    canOperate: connected,
                    canWriteSourceControl: connected,
                    isPenSocket: true,
                    providers: [],
                    activeProjectRoot: nil,
                    newProjectPublishTargets: [],
                    baseDirectory: nil,
                    canReadFilesystem: connected,
                    canWriteFilesystem: connected,
                    supportsCloneTracking: connected
                )
                environment.createsByTitle = connected
                return environment
            }
        }
    }

    func setPinned(groupID: String, pinned: Bool) async throws {
        let core = try requireClient()
        let (envID, projectID) = try resolveGroupTarget(groupID: groupID, core: core)
        _ = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "update_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["projectId": projectID, "pinned": pinned]),
            clientRequestID: UUID().uuidString
        )
    }

    func setArchived(groupID: String, archived: Bool) async throws {
        let core = try requireClient()
        let (envID, projectID) = try resolveGroupTarget(groupID: groupID, core: core)
        _ = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "update_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["projectId": projectID, "archived": archived]),
            clientRequestID: UUID().uuidString
        )
    }

    func rename(groupID: String, title: String) async throws {
        let core = try requireClient()
        let (envID, projectID) = try resolveGroupTarget(groupID: groupID, core: core)
        _ = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "update_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["projectId": projectID, "title": title]),
            clientRequestID: UUID().uuidString
        )
    }

    func remove(groupID: String) async throws {
        let core = try requireClient()
        let (envID, projectID) = try resolveGroupTarget(groupID: groupID, core: core)
        _ = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "delete_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["projectId": projectID, "force": true]),
            clientRequestID: UUID().uuidString
        )
        core.frames.catalog.removeProject(environmentID: envID, projectID: projectID)
    }

    func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws {
        let core = try requireClient()
        for member in members {
            _ = try await core.performCanonicalRPC(
                environmentID: member.environmentId,
                method: "delete_project",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["projectId": member.projectId, "force": true]),
                clientRequestID: UUID().uuidString
            )
            core.frames.catalog.removeProject(environmentID: member.environmentId, projectID: member.projectId)
        }
    }

    func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws {
        let core = try requireClient()
        let (envID, projectID) = try resolveGroupTarget(groupID: groupID, core: core)
        let params: [String: Any] = mode == .inherit
            ? ["projectId": projectID, "defaultThreadEnvMode": NSNull()]
            : ["projectId": projectID, "defaultThreadEnvMode": mode.rawValue]
        _ = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "update_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws {
        let core = try requireClient()
        _ = try resolveGroupTarget(groupID: groupID, core: core)
        throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Worktree submodule mode update is not exposed on this host protocol."))
    }

    func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup {
        let core = try requireClient()
        let envID = try core.requireExplicitEnvironmentID(environmentID)
        let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
        let title = URL(fileURLWithPath: trimmed).lastPathComponent.isEmpty ? trimmed : URL(fileURLWithPath: trimmed).lastPathComponent
        let raw = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "create_project",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "title": title,
                "workspaceRoot": trimmed,
            ]),
            clientRequestID: UUID().uuidString
        )
        let detail = Self.parseCreatedProject(from: raw, environmentID: envID, fallbackTitle: title, fallbackRoot: trimmed)
        core.frames.catalog.upsertProject(detail)
        return Self.makeGroup(from: detail, core: core)
    }

    func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation {
        let core = try requireClient()
        let envID = try core.requireExplicitEnvironmentID(environmentID)
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let request = UnansweredNewProjects.shared.requestID(environmentID: envID, title: trimmed)
        let raw: String?
        do {
            raw = try await core.performCanonicalRPC(
                environmentID: envID,
                method: "create_project",
                // A project made from its title takes only a title (goat2-host-projects frames.rs).
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["title": trimmed]),
                clientRequestID: request
            )
        } catch {
            if !LiveGoatCoreClient.mayHaveReachedHost(error) { UnansweredNewProjects.shared.answered(environmentID: envID, title: trimmed) }
            throw error
        }
        UnansweredNewProjects.shared.answered(environmentID: envID, title: trimmed)
        let detail = Self.parseCreatedProject(from: raw, environmentID: envID, fallbackTitle: trimmed, fallbackRoot: "")
        core.frames.catalog.upsertProject(detail)
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw)
        let createdObj = (root?["projectCreated"] as? [String: Any]) ?? root
        let commitError = createdObj?["commitError"] as? String
        return NewProjectCreation(projectID: detail.id, workspaceRoot: detail.workspaceRoot, commitError: commitError)
    }

    /// GitHub, as on Android, and only while the computer is signed in there.
    func newProjectPublishTargets(environmentID: String) async throws -> [NewProjectPublishTarget] {
        let core = try requireClient()
        let envID = try core.requireExplicitEnvironmentID(environmentID)
        let raw = try await core.performCanonicalRPC(
            environmentID: envID, method: "forge_providers", paramsJSON: "{}", clientRequestID: UUID().uuidString
        )
        let account = LiveGoatCoreClient.parseGitPublishAccount(LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:], provider: "github")
        return account.login.map { [NewProjectPublishTarget(id: "github", label: "GitHub", owner: $0)] } ?? []
    }

    func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws {
        let core = try requireClient()
        let envID = try core.requireExplicitEnvironmentID(environmentID)
        let trimmedRepo = repository.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedProvider = providerID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedCwd = cwd.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.namesOwner(repository: trimmedRepo),
              !trimmedProvider.isEmpty,
              !trimmedCwd.isEmpty else {
            throw GoatCoreError.rpcFailure(
                message: GoatL10n.sourceText("Repository must specify an account/owner (e.g. 'owner/repo') to publish.")
            )
        }
        // The owner can be an organisation. The host publishes as the person signed in there and compares that account.
        let providers = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "forge_providers",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["cwd": trimmedCwd]),
            clientRequestID: UUID().uuidString
        )
        let account = LiveGoatCoreClient.parseGitPublishAccount(
            LiveGoatCoreClientProjections.parseJSONObject(providers) ?? [:], provider: trimmedProvider
        )
        guard let expectedAccount = account.login else {
            throw GoatCoreError.rpcFailure(message: ForgeText.publishNeedsSignIn.string())
        }
        _ = try await core.performCanonicalRPC(
            environmentID: envID,
            method: "publish_repository",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON([
                "cwd": trimmedCwd,
                "provider": trimmedProvider,
                "repository": trimmedRepo,
                "expectedAccount": expectedAccount,
                "visibility": "private",
                "remoteName": "origin",
                "protocol": "https",
                "cwdOnlyIntent": GitCwdOnlyIntentKind.project.rawValue,
            ]),
            clientRequestID: UUID().uuidString,
            timeoutMs: LiveGoatCoreClient.slowGitTimeoutMs
        )
    }

    func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? {
        guard let core = client else { return nil }
        let deadline = Date().timeIntervalSinceReferenceDate + Double(max(timeoutMs, 0)) / 1000.0
        repeat {
            if let found = core.frames.catalog.liveProjects(environmentID: environmentID).first(where: { $0.id == projectID }) {
                return Self.makeGroup(from: found, core: core)
            }
            if !(Date().timeIntervalSinceReferenceDate < deadline) { break }
            try? await Task.sleep(for: .milliseconds(50))
        } while Date().timeIntervalSinceReferenceDate < deadline
        return nil
    }

    func startProjectClone(
        environmentID: String,
        projectID: String,
        title: String,
        remoteURL: String,
        destinationPath: String
    ) async throws -> String {
        _ = (environmentID, projectID, title, remoteURL, destinationPath)
        // `clone_project` is `LocalUiOnly` on paired phone sockets (`phone_policy.rs:829`).
        throw GoatCoreError.rpcFailure(
            message: GoatL10n.sourceText("Cloning repositories is only available from GOAT on desktop or web.")
        )
    }

    func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Enter a repository URL or owner/name."))
        }
        let remoteURL: String
        if trimmed.hasPrefix("https://") || trimmed.hasPrefix("http://") || trimmed.hasPrefix("git@") {
            remoteURL = trimmed
        } else {
            let host = providerID.lowercased() == "gitlab" ? "gitlab.com" : "github.com"
            remoteURL = "https://\(host)/\(trimmed).git"
        }
        let title = URL(fileURLWithPath: trimmed).deletingPathExtension().lastPathComponent
        return AddProjectRepositoryRef(title: title.isEmpty ? trimmed : title, remoteURL: remoteURL)
    }

    func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup {
        let core = try requireClient()
        let title = URL(fileURLWithPath: destinationPath).lastPathComponent
        let projectID = try await startProjectClone(
            environmentID: environmentID,
            projectID: UUID().uuidString,
            title: title,
            remoteURL: remoteURL,
            destinationPath: destinationPath
        )
        let detail = LiveProjectDetail(
            id: projectID,
            environmentID: environmentID,
            title: title,
            workspaceRoot: destinationPath,
            repositoryIdentity: nil,
            isPinned: false,
            isArchived: false,
            isScratch: false,
            isGitRepository: true,
            defaultModelID: nil,
            threadEnvMode: .inherit,
            submoduleMode: .inherit
        )
        core.frames.catalog.upsertProject(detail)
        return Self.makeGroup(from: detail, core: core)
    }

    // MARK: - Helpers

    private func resolveGroupTarget(groupID: String, core: LiveGoatCoreClient) throws -> (environmentID: String, projectID: String) {
        if let found = core.frames.catalog.liveProjects().first(where: { "\($0.environmentID):\($0.id)" == groupID || $0.id == groupID }) {
            return (found.environmentID, found.id)
        }
        let parts = groupID.split(separator: ":", maxSplits: 1)
        if parts.count == 2 {
            return (String(parts[0]), String(parts[1]))
        }
        let envID = try core.resolveEnvironmentID(explicit: nil)
        return (envID, groupID)
    }

    private static func namesOwner(repository: String) -> Bool {
        let parts = repository.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false)
        guard parts.count == 2 else { return false }
        let owner = String(parts[0]).trimmingCharacters(in: .whitespacesAndNewlines)
        let repoName = String(parts[1]).trimmingCharacters(in: .whitespacesAndNewlines)
        return !owner.isEmpty && owner.count <= 100 && !repoName.isEmpty
    }

    private static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func parseCreatedProject(
        from rawJSON: String?,
        environmentID: String,
        fallbackTitle: String,
        fallbackRoot: String
    ) -> LiveProjectDetail {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON)
        // `ProjectCreateResult` flattens `Project` fields directly onto `value.projectCreated`.
        let created = (root?["projectCreated"] as? [String: Any]) ?? root
        let projectObj = (created?["id"] != nil ? created : (created?["project"] as? [String: Any])) ?? created
        let id = Self.nonEmpty(projectObj?["id"]) ?? UUID().uuidString
        let title = Self.nonEmpty(projectObj?["title"]) ?? fallbackTitle
        let workspaceRoot = Self.nonEmpty(projectObj?["workspaceRoot"]) ?? fallbackRoot
        let defaultModelID = Self.nonEmpty((projectObj?["defaultModelSelection"] as? [String: Any])?["model"])
        let envMode: ProjectThreadEnvMode
        switch (projectObj?["defaultThreadEnvMode"] as? String)?.lowercased() {
        case "local": envMode = .local
        case "worktree": envMode = .worktree
        default: envMode = .inherit
        }
        return LiveProjectDetail(
            id: id,
            environmentID: environmentID,
            title: title,
            workspaceRoot: workspaceRoot,
            repositoryIdentity: Self.nonEmpty((projectObj?["repositoryIdentity"] as? [String: Any])?["canonicalKey"]),
            isPinned: Self.nonEmpty(projectObj?["pinnedAt"]) != nil,
            isArchived: Self.nonEmpty(projectObj?["archivedAt"]) != nil,
            isScratch: false,
            isGitRepository: true,
            defaultModelID: defaultModelID,
            threadEnvMode: envMode,
            submoduleMode: .inherit
        )
    }

    private static func makeGroup(from detail: LiveProjectDetail, core: LiveGoatCoreClient) -> ManagedProjectGroup {
        let isOnline = core.lock.withLock { core.socketIDByEnv[detail.environmentID] != nil }
        let envLabel = core.machineDisplayName(for: detail.environmentID)
        let member = ManagedProjectMember(
            projectId: detail.id,
            environmentId: detail.environmentID,
            environmentLabel: envLabel,
            title: detail.title,
            workspaceRoot: detail.workspaceRoot,
            isOnline: isOnline,
            repositoryCanonicalKey: detail.repositoryIdentity
        )
        return ManagedProjectGroup(
            id: "\(detail.environmentID):\(detail.id)",
            displayName: detail.title,
            members: [member],
            groupMemberCount: 1,
            hasOtherMembers: false,
            isPinned: detail.isPinned,
            isArchived: detail.isArchived,
            canOrganize: isOnline,
            canOperate: isOnline,
            threadCount: nil,
            isScratch: detail.isScratch,
            threadEnvMode: detail.threadEnvMode,
            submoduleMode: detail.submoduleMode
        )
    }
}

/// The request ID of a new project whose answer got lost. The same title on the same computer repeats it, so a second try makes
/// no second project.
final class UnansweredNewProjects: @unchecked Sendable {
    static let shared = UnansweredNewProjects()
    private let lock = NSLock()
    private var requests: [String: String] = [:]

    func requestID(environmentID: String, title: String) -> String {
        lock.withLock {
            let key = "\(environmentID)|\(title)"
            if let known = requests[key] { return known }
            let new = UUID().uuidString
            requests[key] = new
            return new
        }
    }

    func answered(environmentID: String, title: String) { lock.withLock { requests["\(environmentID)|\(title)"] = nil } }
}
