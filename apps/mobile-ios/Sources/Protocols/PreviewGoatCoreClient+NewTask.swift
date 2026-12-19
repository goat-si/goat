import Foundation

/// Preview new-task data: two connected Macs and a relay machine, a few projects (one scratch, one cloning), paged
/// branches and an in-memory, idempotent new-thread outbox. Tests read the spies.
final class PreviewNewTaskBacking: @unchecked Sendable {
    let lock = NSLock()
    var context: NewTaskContextSnapshot = PreviewNewTaskBacking.sampleContext
    var branchesByCwd: [String: [NewTaskBranchRef]] = PreviewNewTaskBacking.sampleBranches
    var isAtRepositoryRootByCwd: [String: Bool?] = [:]
    var enqueuedByMessageID: [String: (GoatThreadRef, NewTaskEnqueueRequest)] = [:]
    var enqueueOrder: [String] = []
    var switchedRefs: [String] = []
    var branchReads: [String] = []
    var contextLoadCount = 0
    var pageSize = 20
    /// Add project against the same machines as the new-task snapshot, so a created project shows up in it.
    var projectsClient: (any ProjectsManagerClient)? = PreviewProjectsManagerClient(
        projects: [],
        environments: PreviewProjectsManagerClient.sampleEnvironments.prefix(1).map { environment in
            var environment = environment
            environment.id = "mac-studio"
            environment.label = "mac-studio"
            return environment
        }
    )
    /// Test control: the next enqueue commits, then reports a lost answer (a crash or timeout after the commit).
    var failNextEnqueueAfterCommit = false
    /// Test control: `newThreadEnqueueStatus` throws (the outbox cannot be asked).
    var enqueueStatusError: GoatCoreError?
    /// Test control: only the new-task snapshot load fails.
    var contextError: GoatCoreError?

    static var sampleContext: NewTaskContextSnapshot {
        let models = NewTaskEnvironmentModels(models: PreviewGoatCoreFixtures.sampleModels)
        return NewTaskContextSnapshot(
            environments: [
                NewTaskEnvironmentOption(id: "mac-studio", label: "mac-studio", kind: .desktop, isDefault: true),
                NewTaskEnvironmentOption(id: "macbookpro2", label: "macbookpro2", kind: .laptop),
                NewTaskEnvironmentOption(id: "cc-linux-01", label: "cc-linux-01", kind: .server, phase: .offline),
            ],
            projects: [
                NewTaskProjectOption(
                    id: "proj-goat", environmentId: "mac-studio", title: "goat", workspaceRoot: "/Users/jun/Developer/goat",
                    repositoryIdentity: "goat-si/goat", isPinned: true
                ),
                NewTaskProjectOption(
                    id: "proj-kim-wiki", environmentId: "mac-studio", title: "kim_wiki", workspaceRoot: "/Users/jun/kim_wiki",
                    repositoryIdentity: "jun/kim_wiki"
                ),
                NewTaskProjectOption(
                    id: "proj-goat-mbp", environmentId: "macbookpro2", title: "goat", workspaceRoot: "/Users/jun/src/goat",
                    repositoryIdentity: "goat-si/goat"
                ),
                NewTaskProjectOption(
                    id: newTaskNoProjectStartLocationID, environmentId: "mac-studio", title: "No project", workspaceRoot: "~",
                    isGitRepository: false, isScratch: true
                ),
            ],
            modelsByEnvironment: ["mac-studio": models, "macbookpro2": models],
            supportsAttachmentImport: true,
            maxAttachments: 10
        )
    }

    static var sampleBranches: [String: [NewTaskBranchRef]] {
        var local = [
            NewTaskBranchRef(name: "main", upstreamRef: "refs/remotes/origin/main", current: true, isDefault: true),
            NewTaskBranchRef(name: "goat2", upstreamRef: "refs/remotes/origin/goat2", worktreePath: "/Users/jun/.goat2/worktrees/goat2/goat2"),
        ]
        local += (1...24).map { NewTaskBranchRef(name: String(format: "feature/ios-%02d", $0)) }
        let remote = [
            NewTaskBranchRef(name: "origin/main", isRemote: true, remoteName: "origin", isDefault: true),
            NewTaskBranchRef(name: "origin/goat2", isRemote: true, remoteName: "origin"),
            NewTaskBranchRef(name: "origin/release/1.2", isRemote: true, remoteName: "origin"),
        ]
        return ["/Users/jun/Developer/goat": local + remote, "/Users/jun/src/goat": local + remote]
    }
}

extension PreviewGoatCoreClient {
    public func loadNewTaskContext() async throws -> NewTaskContextSnapshot {
        if let forcedError { throw forcedError }
        if let error = newTask.lock.withLock({ newTask.contextError }) { throw error }
        var context = newTask.lock.withLock {
            newTask.contextLoadCount += 1
            return newTask.context
        }
        // Projects made through Add project (one host catalog in the live core).
        if let projectsClient = newTask.lock.withLock({ newTask.projectsClient }),
           let groups = try? await projectsClient.loadProjects() {
            let machines = Set(context.environments.map(\.id))
            for member in groups.flatMap(\.members) where machines.contains(member.environmentId)
                && !context.projects.contains(where: { $0.environmentId == member.environmentId && $0.id == member.projectId }) {
                context.projects.append(NewTaskProjectOption(
                    id: member.projectId, environmentId: member.environmentId, title: member.title,
                    workspaceRoot: member.workspaceRoot, repositoryIdentity: member.repositoryCanonicalKey
                ))
            }
        }
        return context
    }

    public func openScratchLocation(environmentId: String) async throws -> NewTaskStartLocation {
        if let forcedError { throw forcedError }
        return NewTaskStartLocation(environmentId: environmentId, projectId: newTaskNoProjectStartLocationID, cwd: "~")
    }

    public func loadNewTaskBranches(
        environmentId: String,
        cwd: String,
        query: String,
        refKind: NewTaskRefKind,
        cursor: Int?,
        refresh: Bool
    ) async throws -> NewTaskBranchPage {
        if let forcedError { throw forcedError }
        return newTask.lock.withLock {
            newTask.branchReads.append("\(cwd)|\(query)|\(refKind.rawValue)|\(cursor.map(String.init) ?? "-")|\(refresh)")
            let all = (newTask.branchesByCwd[cwd] ?? []).filter { ref in
                switch refKind {
                case .local: return !ref.isRemote
                case .remote: return ref.isRemote
                case .all: return true
                }
            }
            let matching = query.isEmpty ? all : all.filter { $0.name.localizedCaseInsensitiveContains(query) }
            let start = min(cursor ?? 0, matching.count)
            let end = min(start + newTask.pageSize, matching.count)
            let root = newTask.isAtRepositoryRootByCwd[cwd] ?? true
            return NewTaskBranchPage(
                refs: Array(matching[start..<end]),
                nextCursor: end < matching.count ? end : nil,
                isAtRepositoryRoot: root
            )
        }
    }

    public func switchNewTaskBranch(environmentId: String, cwd: String, refName: String) async throws -> String? {
        if let forcedError { throw forcedError }
        return newTask.lock.withLock {
            newTask.switchedRefs.append(refName)
            let local = refName.hasPrefix("origin/") ? String(refName.dropFirst("origin/".count)) : refName
            if var refs = newTask.branchesByCwd[cwd] {
                for index in refs.indices where !refs[index].isRemote {
                    refs[index].current = refs[index].name == local
                }
                if !refs.contains(where: { !$0.isRemote && $0.name == local }) {
                    refs.insert(NewTaskBranchRef(name: local, upstreamRef: "refs/remotes/\(refName)", current: true), at: 0)
                }
                newTask.branchesByCwd[cwd] = refs
            }
            return local
        }
    }

    public func enqueueNewThread(_ request: NewTaskEnqueueRequest) async throws -> GoatThreadRef {
        if let forcedError { throw forcedError }
        let (ref, lostAnswer, isNew, projectTitle) = newTask.lock.withLock { () -> (GoatThreadRef, Bool, Bool, String?) in
            if let existing = newTask.enqueuedByMessageID[request.messageId] { return (existing.0, false, false, nil) }
            let ref = GoatThreadRef(environmentId: request.environmentId, threadId: request.threadId)
            newTask.enqueuedByMessageID[request.messageId] = (ref, request)
            newTask.enqueueOrder.append(request.messageId)
            let lost = newTask.failNextEnqueueAfterCommit
            newTask.failNextEnqueueAfterCommit = false
            let title = newTask.context.projects.first {
                $0.environmentId == request.environmentId && $0.id == request.projectId
            }?.title
            return (ref, lost, true, title)
        }
        // The demo outbox delivers at once: the thread starts with the first message, so the Thread screen the draft
        // opens loads it (keeper walk of 7e0363f550 found "Thread not found" there).
        if isNew { startPreviewThread(request, projectTitle: projectTitle) }
        if lostAnswer { throw GoatCoreError.rpcFailure(message: "The outbox did not answer.") }
        return ref
    }

    /// Lists the started thread on the Threads tab and gives it the person's first message, as the host does once
    /// the outbox delivers a creation (RN `threadOutboxDelivery.ts`).
    private func startPreviewThread(_ request: NewTaskEnqueueRequest, projectTitle: String?) {
        let title = PreviewGoatCoreClient.unsentThreadTitle(text: request.text, attachmentCount: request.attachments.count)
        let attachmentSuffix = request.attachments.isEmpty
            ? ""
            : "\n\nAttachments: " + request.attachments.map(\.fileName).joined(separator: ", ")
        lock.withLock {
            guard !snapshot.threads.contains(where: { $0.id == request.threadId }) else { return }
            let machineName = snapshot.machines.first { $0.id == request.environmentId }?.name ?? request.environmentId
            let summary = ThreadSummary(
                id: request.threadId,
                title: title,
                projectName: projectTitle ?? "",
                machineName: machineName,
                previewText: "",
                runState: ThreadListStatus.working.runState,
                unreadCount: 0,
                isPinned: false,
                isArchived: false,
                isOwnedAgent: true,
                machineID: request.environmentId,
                status: .working,
                projectID: request.projectId,
                projectTitle: projectTitle,
                projectWorkspaceRoot: request.cwd,
                updatedAt: request.createdAt
            )
            snapshot = copySnapshot(threads: [summary] + snapshot.threads)
            composerConfigByThreadID[request.threadId] = request.configuration
            messagesByThreadID[request.threadId] = [
                ThreadMessageItem(
                    id: "msg-\(request.messageId)",
                    role: .user,
                    authorLabel: "You",
                    body: request.text.trimmingCharacters(in: .whitespacesAndNewlines) + attachmentSuffix,
                    timestampLabel: "",
                    isStreaming: false,
                    createdAt: request.createdAt,
                    updatedAt: request.createdAt
                ),
            ]
        }
    }

    /// RN `deriveUnsentThreadTitle` (`lib/projectThreadStartTurn.ts:91-108`, `threadTitle.ts:13-31`): the prompt with
    /// its whitespace collapsed, at most 72 characters, or the attachment count for an attachment-only start.
    static func unsentThreadTitle(text: String, attachmentCount: Int) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty && attachmentCount > 0 {
            return attachmentCount == 1 ? "1 attachment" : "\(attachmentCount) attachments"
        }
        let collapsed = trimmed.split(whereSeparator: \.isWhitespace).joined(separator: " ").precomposedStringWithCanonicalMapping
        let title = collapsed.isEmpty ? "New thread" : collapsed
        guard title.count > 72 else { return title }
        return String(title.prefix(69)).trimmingCharacters(in: .whitespaces) + "..."
    }

    public func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? {
        if let forcedError { throw forcedError }
        if let error = newTask.lock.withLock({ newTask.enqueueStatusError }) { throw error }
        return newTask.lock.withLock { newTask.enqueuedByMessageID[messageId]?.0 }
    }

    public func pendingNewThreadCreations() async throws -> [NewTaskPendingCreation] {
        if let forcedError { throw forcedError }
        return []
    }

    public var projectsManagerClient: (any ProjectsManagerClient)? {
        newTask.lock.withLock { newTask.projectsClient }
    }

    // MARK: Test and preview controls

    public var retriedPendingCreationEntryIDs: [String] { [] }
    public var cancelledPendingCreationEntryIDs: [String] { [] }

    public func setPendingNewThreadCreationState(
        entryID: String,
        status: OutboxEntryStatus,
        waitReason: OutboxMessageWaitReason?
    ) {}

    public func deliverPendingNewThreadCreation(entryID: String) {}

    public var newTaskContext: NewTaskContextSnapshot {
        get { newTask.lock.withLock { newTask.context } }
        set { newTask.lock.withLock { newTask.context = newValue } }
    }

    public var enqueuedNewThreadMessageIDs: [String] { newTask.lock.withLock { newTask.enqueueOrder } }

    public func enqueuedNewThreadRequest(messageId: String) -> NewTaskEnqueueRequest? {
        newTask.lock.withLock { newTask.enqueuedByMessageID[messageId]?.1 }
    }

    public var switchedNewTaskBranches: [String] { newTask.lock.withLock { newTask.switchedRefs } }
    public var newTaskBranchReads: [String] { newTask.lock.withLock { newTask.branchReads } }
    public var newTaskContextLoadCount: Int { newTask.lock.withLock { newTask.contextLoadCount } }

    public func setNewTaskBranches(_ refs: [NewTaskBranchRef], cwd: String, isAtRepositoryRoot: Bool? = true) {
        newTask.lock.withLock {
            newTask.branchesByCwd[cwd] = refs
            newTask.isAtRepositoryRootByCwd[cwd] = isAtRepositoryRoot
        }
    }

    public func setNewTaskBranchPageSize(_ size: Int) {
        newTask.lock.withLock { newTask.pageSize = max(1, size) }
    }

    public func setProjectsManagerClient(_ client: (any ProjectsManagerClient)?) {
        newTask.lock.withLock { newTask.projectsClient = client }
    }

    public func failNextNewThreadEnqueueAfterCommit() {
        newTask.lock.withLock { newTask.failNextEnqueueAfterCommit = true }
    }

    public func setNewThreadEnqueueStatusError(_ error: GoatCoreError?) {
        newTask.lock.withLock { newTask.enqueueStatusError = error }
    }

    public func setNewTaskContextLoadError(_ error: GoatCoreError?) {
        newTask.lock.withLock { newTask.contextError = error }
    }
}
