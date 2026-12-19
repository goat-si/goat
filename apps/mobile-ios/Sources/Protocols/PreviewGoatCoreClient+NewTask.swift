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
    var pendingCreationsByEntryID: [String: NewTaskPendingCreation] = [:]
    var pendingCreationOrder: [String] = []
    var deliveredNewThreadEntryIDs: Set<String> = []
    var retriedPendingCreationEntryIDs: [String] = []
    var cancelledPendingCreationEntryIDs: [String] = []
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
    /// Test control: whether this client lists pending creations, and a failure for that listing.
    var pendingCreationsServed = true
    var pendingCreationsError: GoatCoreError?
    var pendingCreationsCalls = 0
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
        let snapshotOffline = lock.withLock { () -> Bool in
            if simulateOfflineForThreadIDsUnsafe.contains(request.threadId) {
                return true
            }
            if let machine = snapshot.machines.first(where: { $0.id == request.environmentId }) {
                return !machine.status.countsAsOnline
            }
            return false
        }
        let entryID = NewTaskPendingDrafts.outboxEntryID(forMessageId: request.messageId)
        let (ref, lostAnswer, isNew, isOffline, projectTitle, pendingCreation) = newTask.lock.withLock {
            () -> (GoatThreadRef, Bool, Bool, Bool, String?, NewTaskPendingCreation?) in
            if let existing = newTask.enqueuedByMessageID[request.messageId] {
                return (existing.0, false, false, false, nil, nil)
            }
            let ref = GoatThreadRef(environmentId: request.environmentId, threadId: request.threadId)
            newTask.enqueuedByMessageID[request.messageId] = (ref, request)
            newTask.enqueueOrder.append(request.messageId)
            let lost = newTask.failNextEnqueueAfterCommit
            newTask.failNextEnqueueAfterCommit = false
            let env = newTask.context.environment(request.environmentId)
            let offline = (env.map { !$0.isConnected || !$0.canOperate } ?? false) || snapshotOffline
            let title = newTask.context.projects.first {
                $0.environmentId == request.environmentId && $0.id == request.projectId
            }?.title
            if offline {
                let creation = NewTaskPendingCreation(
                    messageId: request.messageId,
                    outboxEntryID: entryID,
                    threadRef: ref,
                    environmentId: request.environmentId,
                    projectId: request.projectId,
                    projectTitle: title,
                    cwd: request.cwd,
                    branch: request.workspace.branch?.name ?? request.currentCheckoutBranch,
                    text: request.text,
                    attachmentCount: request.attachments.count,
                    createdAt: request.createdAt,
                    status: .queued,
                    waitReason: .offline
                )
                newTask.pendingCreationsByEntryID[entryID] = creation
                if !newTask.pendingCreationOrder.contains(entryID) {
                    newTask.pendingCreationOrder.append(entryID)
                }
                return (ref, lost, true, true, title, creation)
            }
            newTask.deliveredNewThreadEntryIDs.insert(entryID)
            return (ref, lost, true, false, title, nil)
        }
        if isNew {
            if isOffline, let pendingCreation {
                lock.withLock {
                    outboxEntriesByID[entryID] = OutboxMessageEntry(
                        id: entryID,
                        threadID: request.threadId,
                        text: request.text,
                        attachments: request.attachments,
                        createdAt: request.createdAt,
                        waitReason: pendingCreation.waitReason,
                        status: pendingCreation.status
                    )
                }
            } else {
                // Online demo outbox delivers at once: the thread starts with the first message, so the Thread screen
                // the draft opens loads it (keeper walk of 7e0363f550 found "Thread not found" there).
                startPreviewThread(request, projectTitle: projectTitle)
            }
            NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: self)
        }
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
        if let error = newTask.lock.withLock({ () -> GoatCoreError? in
            newTask.pendingCreationsCalls += 1
            return newTask.pendingCreationsError
        }) { throw error }
        return newTask.lock.withLock {
            newTask.pendingCreationOrder.compactMap { newTask.pendingCreationsByEntryID[$0] }
        }
    }

    public var servesPendingNewThreadCreations: Bool { newTask.lock.withLock { newTask.pendingCreationsServed } }

    func retryPendingNewThreadCreation(entryID: String) async throws -> ThreadMessageItem? {
        let lookup = newTask.lock.withLock { () -> (NewTaskPendingCreation, NewTaskEnqueueRequest?, Bool)? in
            guard let creation = newTask.pendingCreationsByEntryID[entryID] else { return nil }
            let env = newTask.context.environment(creation.environmentId)
            let envOffline = env.map { !$0.isConnected || !$0.canOperate } ?? false
            return (creation, newTask.enqueuedByMessageID[creation.messageId]?.1, envOffline)
        }
        guard let (creation, request, envOffline) = lookup else { return nil }
        try lock.withLock {
            guard !inFlightOutboxRetryIDs.contains(entryID) else {
                throw GoatCoreError.rpcFailure(message: "Outbox item \(entryID) is already being retried.")
            }
            if envOffline || simulateOfflineForThreadIDsUnsafe.contains(creation.threadRef.threadId) {
                throw GoatCoreError.environmentOffline(environmentID: creation.environmentId)
            }
            inFlightOutboxRetryIDs.insert(entryID)
        }
        defer {
            lock.withLock { _ = inFlightOutboxRetryIDs.remove(entryID) }
        }
        newTask.lock.withLock {
            newTask.retriedPendingCreationEntryIDs.append(entryID)
            newTask.pendingCreationsByEntryID.removeValue(forKey: entryID)
            newTask.pendingCreationOrder.removeAll { $0 == entryID }
            newTask.deliveredNewThreadEntryIDs.insert(entryID)
        }
        lock.withLock {
            _ = outboxEntriesByID.removeValue(forKey: entryID)
        }
        if let request {
            startPreviewThread(request, projectTitle: creation.projectTitle)
        }
        NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: self)
        let now = Date()
        return ThreadMessageItem(
            id: "msg-\(creation.messageId)",
            role: .user,
            authorLabel: "You",
            body: creation.text.trimmingCharacters(in: .whitespacesAndNewlines),
            timestampLabel: "",
            isStreaming: false,
            createdAt: creation.createdAt,
            updatedAt: now
        )
    }

    func cancelPendingNewThreadCreation(entryID: String) throws -> Bool {
        let inFlight = lock.withLock { inFlightOutboxRetryIDs.contains(entryID) }
        if inFlight {
            throw GoatCoreError.rpcFailure(message: "Cannot cancel outbox item \(entryID) while retry is in flight.")
        }
        let handled: Bool = try newTask.lock.withLock {
            if let creation = newTask.pendingCreationsByEntryID[entryID] {
                if creation.status == .sending {
                    throw GoatCoreError.rpcFailure(message: "The pending task is already being sent and cannot be deleted.")
                }
                newTask.pendingCreationsByEntryID.removeValue(forKey: entryID)
                newTask.pendingCreationOrder.removeAll { $0 == entryID }
                newTask.enqueuedByMessageID.removeValue(forKey: creation.messageId)
                newTask.enqueueOrder.removeAll { $0 == creation.messageId }
                newTask.cancelledPendingCreationEntryIDs.append(entryID)
                return true
            }
            if newTask.deliveredNewThreadEntryIDs.contains(entryID) {
                throw GoatCoreError.rpcFailure(message: "The pending task was already sent.")
            }
            return false
        }
        if handled {
            lock.withLock { _ = outboxEntriesByID.removeValue(forKey: entryID) }
            NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: self)
        }
        return handled
    }

    public var projectsManagerClient: (any ProjectsManagerClient)? {
        newTask.lock.withLock { newTask.projectsClient }
    }

    // MARK: Test and preview controls

    public var retriedPendingCreationEntryIDs: [String] {
        newTask.lock.withLock { newTask.retriedPendingCreationEntryIDs }
    }

    public var cancelledPendingCreationEntryIDs: [String] {
        newTask.lock.withLock { newTask.cancelledPendingCreationEntryIDs }
    }

    public func setPendingNewThreadCreationState(
        entryID: String,
        status: OutboxEntryStatus,
        waitReason: OutboxMessageWaitReason?
    ) {
        let updated: NewTaskPendingCreation? = newTask.lock.withLock {
            guard var entry = newTask.pendingCreationsByEntryID[entryID] else { return nil }
            entry.status = status
            entry.waitReason = waitReason
            newTask.pendingCreationsByEntryID[entryID] = entry
            return entry
        }
        guard let updated else { return }
        lock.withLock {
            if let existing = outboxEntriesByID[entryID] {
                outboxEntriesByID[entryID] = OutboxMessageEntry(
                    id: existing.id,
                    threadID: existing.threadID,
                    text: existing.text,
                    attachments: existing.attachments,
                    createdAt: existing.createdAt,
                    waitReason: updated.waitReason,
                    status: updated.status
                )
            }
        }
        NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: self)
    }

    public func deliverPendingNewThreadCreation(entryID: String) {
        let delivered: (NewTaskPendingCreation, NewTaskEnqueueRequest?)? = newTask.lock.withLock {
            guard let creation = newTask.pendingCreationsByEntryID.removeValue(forKey: entryID) else { return nil }
            newTask.pendingCreationOrder.removeAll { $0 == entryID }
            newTask.deliveredNewThreadEntryIDs.insert(entryID)
            return (creation, newTask.enqueuedByMessageID[creation.messageId]?.1)
        }
        guard let (creation, request) = delivered else { return }
        lock.withLock { _ = outboxEntriesByID.removeValue(forKey: entryID) }
        if let request {
            startPreviewThread(request, projectTitle: creation.projectTitle)
        }
        NotificationCenter.default.post(name: .goatPendingOutboxDidChange, object: self)
    }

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

    public func setPendingNewThreadCreationsServed(_ served: Bool) {
        newTask.lock.withLock { newTask.pendingCreationsServed = served }
    }

    public func setPendingNewThreadCreationsError(_ error: GoatCoreError?) {
        newTask.lock.withLock { newTask.pendingCreationsError = error }
    }

    public var pendingNewThreadCreationsCallCount: Int { newTask.lock.withLock { newTask.pendingCreationsCalls } }

    public func setNewTaskContextLoadError(_ error: GoatCoreError?) {
        newTask.lock.withLock { newTask.contextError = error }
    }
}
