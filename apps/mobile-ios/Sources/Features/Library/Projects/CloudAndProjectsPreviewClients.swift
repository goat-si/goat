import Foundation

// Wave 12C split for the 600-line charter cap. Behavior and names are unchanged.
// RN source of truth: origin/goat2 e9ddb6dbec.

// MARK: - Preview clients

public actor PreviewCloudAccountClient: CloudAccountClient {
    public private(set) var snapshot: CloudAccountSnapshot

    public init(snapshot: CloudAccountSnapshot = PreviewCloudAccountClient.sample) {
        self.snapshot = snapshot
    }

    public static let sample = CloudAccountSnapshot(
        status: .signedIn,
        roomState: .connected,
        email: "jun@example.com",
        accountId: "acct-jun",
        machines: [
            CloudAccountMachine(nodeId: "mac-studio", name: "Mac Studio", online: true),
            CloudAccountMachine(nodeId: "macbook", name: "MacBook Pro", online: false),
            CloudAccountMachine(nodeId: "old-mini", name: "Old Mini", online: false, revokedAtMs: 1_700_000_000_000),
        ],
        supportsAppleSignIn: true
    )

    public func loadSnapshot() async throws -> CloudAccountSnapshot { snapshot }

    public func startGoogleSignIn() async throws -> CloudAccountSnapshot {
        snapshot.status = .signingIn
        snapshot.browserSignIn = .inBrowser
        snapshot.error = nil
        return snapshot
    }

    public func continueBrowserSignIn() async throws -> CloudAccountSnapshot {
        snapshot.browserSignIn = .inBrowser
        snapshot.status = .signingIn
        return snapshot
    }

    public func cancelBrowserSignIn() async throws -> CloudAccountSnapshot {
        snapshot.browserSignIn = .none
        snapshot.status = snapshot.hasAccount ? .signedIn : .signedOut
        return snapshot
    }

    public func startAppleSignIn() async throws -> CloudAccountSnapshot {
        snapshot.status = .signingIn
        snapshot.error = nil
        return snapshot
    }

    public func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot {
        let machine = snapshot.machines.first { $0.nodeId == nodeId }
        snapshot.status = .awaitingApproval
        snapshot.pendingApproval = CloudPendingApproval(
            requestId: "acct-" + nodeId,
            nodeId: nodeId,
            machineName: machine?.name ?? nodeId,
            code: "482917",
            expiresAtMs: 1_900_000_000_000,
            startedAtMs: 1_800_000_000_000
        )
        return snapshot
    }

    public func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot? {
        guard snapshot.pendingApproval?.nodeId == nodeId else { return nil }
        snapshot.status = .signedIn
        snapshot.pendingApproval = nil
        snapshot.error = nil
        return snapshot
    }

    public func signOut() async throws -> CloudAccountSnapshot {
        snapshot = .signedOut
        return snapshot
    }
}

public actor PreviewCloudRunClient: CloudRunClient {
    public private(set) var runs: [CloudRunProjectionInput]

    public init(runs: [CloudRunProjectionInput] = PreviewCloudRunClient.sample) {
        self.runs = runs
    }

    public static let sample: [CloudRunProjectionInput] = [
        CloudRunProjectionInput(
            id: "thr-running",
            providerThreadID: "pt-running",
            driver: "cursorCloud",
            runs: [
                CloudRunRecord(id: "run-running", ordinal: 1, status: .running, requestedAtMs: 1_000, startedAtMs: 1_500, userText: "keep going"),
            ],
            task: CloudProviderTask(taskId: "task-running", acceptedAppRunId: "run-running", status: .running, progress: "40%", taskUrl: "https://cursor.com/task/running"),
            retryAllowedByProvider: true
        ),
        CloudRunProjectionInput(
            id: "thr-pr",
            providerThreadID: "pt-pr",
            driver: "claudeCloud",
            runs: [
                CloudRunRecord(id: "run-pr", ordinal: 2, status: .completed, requestedAtMs: 2_000, startedAtMs: 2_100, completedAtMs: 5_000, userText: "open the pull request"),
            ],
            task: CloudProviderTask(taskId: "task-pr", acceptedAppRunId: "run-pr", status: .succeeded, summary: "Opened the pull request", taskUrl: "https://claude.ai/task/pr", prUrl: "https://github.com/acme/repo/pull/7"),
            retryAllowedByProvider: true
        ),
        CloudRunProjectionInput(
            id: "thr-failed",
            providerThreadID: "pt-failed",
            driver: "devinCloud",
            runs: [
                CloudRunRecord(id: "run-failed", ordinal: 3, status: .failed, requestedAtMs: 6_000, startedAtMs: 6_200, completedAtMs: 7_000, userText: "retry the migration"),
            ],
            task: CloudProviderTask(taskId: "task-failed", acceptedAppRunId: "run-failed", status: .failed, error: "runner exited", taskUrl: "https://devin.ai/task/failed"),
            retryAllowedByProvider: true
        ),
    ]

    public func loadRuns() async throws -> [CloudRunProjectionInput] { runs }

    public func retry(threadId: String, runId: String) async throws -> CloudRunProjectionInput {
        guard let current = runs.first(where: { $0.id == threadId }) else {
            throw CloudClientError(message: "Missing cloud run")
        }
        var retried = current
        if let index = retried.runs.firstIndex(where: { $0.id == runId }) {
            retried.runs[index].status = .running
            retried.runs[index].completedAtMs = nil
        }
        retried.task?.status = .running
        retried.task?.error = nil
        if let slot = runs.firstIndex(where: { $0.id == threadId }) {
            runs[slot] = retried
        }
        return retried
    }

    public func open(url: URL) async -> Bool {
        url.scheme?.lowercased() == "https"
    }
}

public struct CloudClientError: Error, Sendable, Equatable, LocalizedError {
    public var message: String
    public var errorDescription: String? { message }

    public init(message: String) {
        self.message = message
    }
}

public actor PreviewProjectsManagerClient: ProjectsManagerClient {
    public private(set) var projects: [ManagedProjectGroup]
    public private(set) var environments: [AddProjectEnvironment]

    public init(
        projects: [ManagedProjectGroup] = PreviewProjectsManagerClient.sampleProjects,
        environments: [AddProjectEnvironment] = PreviewProjectsManagerClient.sampleEnvironments
    ) {
        self.projects = projects
        self.environments = environments
    }

    public static let sampleProjects: [ManagedProjectGroup] = [
        ManagedProjectGroup(
            id: "grp-goat",
            displayName: "goat2",
            members: [
                ManagedProjectMember(projectId: "p-studio", environmentId: "env-mac", environmentLabel: "Mac Studio", title: "goat2", workspaceRoot: "/Users/jun/src/goat2", isOnline: true, repositoryCanonicalKey: "github.com/acme/goat2"),
                ManagedProjectMember(projectId: "p-mini", environmentId: "env-mini", environmentLabel: "Mac mini", title: "goat2", workspaceRoot: "/Users/jun/src/goat2", isOnline: true, repositoryCanonicalKey: "github.com/acme/goat2"),
            ],
            groupMemberCount: 2,
            hasOtherMembers: false,
            isPinned: true,
            isArchived: false,
            canOrganize: true,
            canOperate: true,
            threadCount: 4,
            threadEnvMode: .worktree,
            submoduleMode: .recursive
        ),
        ManagedProjectGroup(
            id: "grp-archive",
            displayName: "old-notes",
            members: [
                ManagedProjectMember(projectId: "p-notes", environmentId: "env-mac", environmentLabel: "Mac Studio", title: "old-notes", workspaceRoot: "/Users/jun/src/old-notes", isOnline: true),
            ],
            groupMemberCount: 1,
            hasOtherMembers: false,
            isPinned: false,
            isArchived: true,
            canOrganize: true,
            canOperate: true,
            threadCount: 0
        ),
        ManagedProjectGroup(
            id: "grp-scratch",
            displayName: "scratch",
            members: [
                ManagedProjectMember(projectId: "p-scratch", environmentId: "env-mac", environmentLabel: "Mac Studio", title: "scratch", workspaceRoot: "/Users/jun/src/scratch", isOnline: true),
            ],
            groupMemberCount: 1,
            hasOtherMembers: false,
            isPinned: false,
            isArchived: false,
            canOrganize: true,
            canOperate: true,
            isScratch: true,
            threadEnvMode: .local
        ),
    ]

    public static let sampleEnvironments: [AddProjectEnvironment] = [
        AddProjectEnvironment(
            id: "env-mac",
            label: "Mac Studio",
            isConnected: true,
            isWindows: false,
            newProjectsRoot: "/Users/jun/src",
            canOperate: true,
            canWriteSourceControl: true,
            isPenSocket: false,
            providers: [
                AddProjectProviderOption(id: "github", label: "GitHub", hint: "owner/repository", isReady: true),
            ],
            activeProjectRoot: "/Users/jun/src/goat2",
            newProjectPublishTargets: [NewProjectPublishTarget(id: "github", label: "GitHub", owner: "jun")],
            baseDirectory: "~/src",
            canReadFilesystem: true,
            canWriteFilesystem: true
        ),
        AddProjectEnvironment(
            id: "env-win",
            label: "Windows desk",
            isConnected: false,
            isWindows: true,
            newProjectsRoot: nil,
            canOperate: false,
            canWriteSourceControl: false,
            isPenSocket: false,
            providers: [],
            activeProjectRoot: nil
        ),
    ]

    public func loadProjects() async throws -> [ManagedProjectGroup] { projects }
    public func loadEnvironments() async throws -> [AddProjectEnvironment] { environments }

    public func setPinned(groupID: String, pinned: Bool) async throws {
        guard let index = projects.firstIndex(where: { $0.id == groupID }) else { return }
        projects[index].isPinned = pinned
    }

    public func setArchived(groupID: String, archived: Bool) async throws {
        guard let index = projects.firstIndex(where: { $0.id == groupID }) else { return }
        projects[index].isArchived = archived
    }

    public func rename(groupID: String, title: String) async throws {
        guard let index = projects.firstIndex(where: { $0.id == groupID }) else { return }
        projects[index].displayName = title
    }

    public func remove(groupID: String) async throws {
        projects.removeAll { $0.id == groupID }
    }

    public func removeMembers(groupID: String, members: [ManagedProjectMember]) async throws {
        guard let index = projects.firstIndex(where: { $0.id == groupID }) else { return }
        let ids = Set(members.map(\.id))
        projects[index].members.removeAll { ids.contains($0.id) }
        projects[index].groupMemberCount -= members.count
        if projects[index].members.isEmpty { projects.remove(at: index) }
    }

    public func setThreadEnvMode(groupID: String, mode: ProjectThreadEnvMode) async throws {
        guard let index = projects.firstIndex(where: { $0.id == groupID }) else { return }
        projects[index].threadEnvMode = mode
    }

    public func setSubmoduleMode(groupID: String, mode: ProjectWorktreeSubmoduleMode) async throws {
        guard let index = projects.firstIndex(where: { $0.id == groupID }) else { return }
        projects[index].submoduleMode = mode
    }

    public func addLocalProject(environmentID: String, path: String) async throws -> ManagedProjectGroup {
        // One id for the group and its member, so waitForProject and the draft hand-off find the same project.
        let id = "grp-" + String(projects.count + 1)
        let group = ManagedProjectGroup(
            id: id,
            displayName: path.split(separator: "/").last.map(String.init) ?? path,
            members: [
                ManagedProjectMember(projectId: id, environmentId: environmentID, title: path, workspaceRoot: path, isOnline: true),
            ],
            groupMemberCount: 1,
            hasOtherMembers: false,
            isPinned: false,
            isArchived: false,
            canOrganize: true,
            canOperate: true
        )
        projects.insert(group, at: 0)
        return group
    }

    public func createNewProject(environmentID: String, name: String) async throws -> NewProjectCreation {
        let group = try await addLocalProject(environmentID: environmentID, path: "/Users/jun/src/" + name)
        return NewProjectCreation(projectID: group.id, workspaceRoot: "/Users/jun/src/" + name)
    }

    public func publishRepository(environmentID: String, cwd: String, providerID: String, repository: String) async throws {}

    public func startProjectClone(environmentID: String, projectID: String, title: String, remoteURL: String, destinationPath: String) async throws -> String {
        let group = try await cloneRepository(environmentID: environmentID, remoteURL: remoteURL, destinationPath: destinationPath)
        return group.id
    }

    public func waitForProject(environmentID: String, projectID: String, timeoutMs: Int) async -> ManagedProjectGroup? {
        projects.first { $0.id == projectID }
    }

    public func lookupRepository(environmentID: String, providerID: String, query: String) async throws -> AddProjectRepositoryRef {
        AddProjectRepositoryRef(title: query, remoteURL: "https://github.com/" + query + ".git")
    }

    public func cloneRepository(environmentID: String, remoteURL: String, destinationPath: String) async throws -> ManagedProjectGroup {
        try await addLocalProject(environmentID: environmentID, path: destinationPath)
    }
}

public actor PreviewQrApprovalClient: QrApprovalClient {
    public init() {}

    public static let meshRequest = QrApprovalRequest(
        kind: .meshJoin,
        challengeID: "mesh-challenge",
        approverNodeID: "mac-studio",
        payloadExpiresAtMs: 1_900_000_000_000
    )

    public static let webRequest = QrApprovalRequest(
        kind: .tempWeb,
        challengeID: "web-challenge",
        approverNodeID: nil,
        payloadExpiresAtMs: 1_900_000_000_000
    )

    public static let meshDetails = QrMeshJoinDetails(
        deviceName: "Mac Studio",
        os: "macOS",
        observedIp: "10.0.0.8",
        region: "Seoul",
        email: "jun@example.com",
        hostFingerprint: "fp-studio",
        expiresAtMs: 1_900_000_000_000
    )

    public static let webDetails = QrTempWebDetails(
        origin: "https://app.trygoat.ai",
        browserLabel: "Safari",
        ipRegion: "10.0.0.8 \u{00B7} Seoul",
        expiresAtMs: 1_900_000_000_000
    )

    public static let sampleHosts = [
        QrApprovalHostOption(id: "mac-studio", label: "Mac Studio", connected: true),
        QrApprovalHostOption(id: "mac-mini", label: "Mac mini", connected: false),
    ]

    public func inspect(_ request: QrApprovalRequest, hostID: String?) async throws -> QrApprovalDetails {
        switch request.kind {
        case .meshJoin: .meshJoin(Self.meshDetails)
        case .tempWeb: .tempWeb(Self.webDetails)
        }
    }

    public func approve(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws {}

    public func requestKeyBinding(hostID: String, pairingGen: Int) async throws -> QrApprovalKeyBindingResult {
        .pendingOwnerConfirmation
    }
}

public actor PreviewIncomingShareStore: IncomingShareStore {
    public private(set) var drafts: [IncomingShareDraft]

    public init(drafts: [IncomingShareDraft] = PreviewIncomingShareStore.sample) {
        self.drafts = drafts
    }

    public static let sample: [IncomingShareDraft] = [
        IncomingShareDraft(id: "share-older", createdAtMs: 1_000, text: "Older note", attachments: [], warnings: []),
        IncomingShareDraft(id: "share-newer", createdAtMs: 2_000, text: "Newer note", attachments: [], warnings: []),
    ]

    public func load() async throws -> [IncomingShareDraft] { drafts }

    public func write(_ draft: IncomingShareDraft) async throws {
        if let index = drafts.firstIndex(where: { $0.id == draft.id }) {
            drafts[index] = draft
        } else {
            drafts.append(draft)
        }
    }

    public func remove(id: String) async throws {
        drafts.removeAll { $0.id == id }
    }
}

public actor PreviewIncomingShareNativeSource: IncomingShareNativeSource {
    public private(set) var payloads: [IncomingSharePayload]
    public private(set) var clearCount = 0

    public init(payloads: [IncomingSharePayload] = []) {
        self.payloads = payloads
    }

    public func pendingPayloads() async throws -> [IncomingSharePayload] { payloads }

    public func clear() async {
        clearCount += 1
        payloads = []
    }
}

/// Preview reader: no platform storage, so it keeps sources as they are and reads no bytes.
public actor PreviewIncomingShareFileReader: IncomingShareFileReader {
    public init() {}
    public func readBase64(_ uri: String) async throws -> String { "" }
    public func removeOwnedFile(_ uri: String) async {}
    public func persistFile(_ uri: String, name: String) async throws -> String? { nil }
    public func readSize(_ uri: String) async -> Int? { nil }
}

