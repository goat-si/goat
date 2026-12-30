import Foundation

/// Row context and the moves of Build 22: under a parent, into a group.
extension ThreadsViewModel {
    func rowActionContext(for row: ThreadListRowModel, destinations: ThreadsTabDestinations,
                          client: any GoatCoreClientProtocol) -> ThreadRowActionContext {
        let thread = row.thread
        let store = threadGroups
        var context = ThreadRowActionContext(
            row: row,
            capabilities: lifecycle.capabilities(forMachine: thread.machineID),
            calls: lifecycle.calls,
            presets: lifecycle.presets(forMachine: thread.machineID),
            workingShelfEnabled: shelves.workingShelfEnabled,
            canOpenArrangement: destinations.arrangeThreads != nil,
            canStartThreadOnBranch: destinations.newThreadOnBranch != nil && ThreadBranchDraft.projectFolder(of: thread) != nil
        )
        // A pinned thread stays in the pinned list whatever its parent, so moving it would show nothing.
        context.canSetParent = client is any GoatThreadQueueBackfillClientProtocol && !thread.isPinned
            && ThreadParentRules.isParentRow(thread)
        context.hasDisplayParent = ThreadParentRules.hasDisplayParent(thread)
        context.canMoveToProject = row.lifecycle.canOperate && ThreadProjectMove.isMovable(thread)
            && (client as? any ThreadProjectMoveClient)?.offersProjectMove(threadID: thread.id) == true
        context.groups = store.groupOptions(for: thread, client: client)
        context.canCreateGroup = store.groupEnvironmentID(for: thread, client: client) != nil
        // A thread behind another computer forks there, and only a host that says so can do it.
        let forksHere = !row.lifecycle.isRemote || (client as? any ThreadListRoutingClient).flatMap { routing in
            routing.groupRoute(threadID: thread.id).flatMap { routing.listFacts?.forksRemoteThreads(environmentID: $0.environmentID) }
        } == true
        context.canFork = row.lifecycle.canOperate && forksHere && ThreadSessionActionsClientResolver.resolve(client) != nil
        context.canForkIntoWorktree = context.canFork
            && ThreadDetailViewModel.offersForkIntoWorktree(client: client, isMainThread: (thread.sideChatOfThreadID ?? "").isEmpty)
        return context
    }

    func fork(_ thread: ThreadSummary, newWorktree: Bool, client: any GoatCoreClientProtocol, destinations: ThreadsTabDestinations,
              refresh: @escaping @MainActor () async -> Void) async {
        guard let actions = ThreadSessionActionsClientResolver.resolve(client), inFlightActionThreadIDs.insert(thread.id).inserted else { return }
        defer { inFlightActionThreadIDs.remove(thread.id) }
        var forked: ThreadSummary?
        await run(GoatL10n.sourceText("Could not fork thread", ko: "스레드를 포크하지 못했습니다"), refresh) {
            if newWorktree {
                guard let forking = actions as? any ThreadForkWorktreeClient else { throw GoatCoreError.coreBindingNotAttached(operation: "forkThread") }
                forked = try await forking.forkThread(threadID: thread.id, runID: nil, title: thread.title, worktree: ThreadForkWorktreeOptions())
            } else {
                forked = try await actions.forkThread(threadID: thread.id, runID: nil, title: thread.title)
            }
        }
        if let forked { destinations.openRoute(.thread(.existing(GoatThreadRef(environmentId: forked.machineID, threadId: forked.id)))) }
    }

    /// Web `useThreadParent` move: nil puts the thread back at the top level.
    func setThreadParent(_ thread: ThreadSummary, to parent: ThreadSummary?, client: any GoatCoreClientProtocol,
                         refresh: @escaping @MainActor () async -> Void) async {
        guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
        defer { inFlightActionThreadIDs.remove(thread.id) }
        await run(ThreadOrganizeCopy.moveFailed(GoatL10n.activeLocale), refresh) {
            guard let parents = client as? any GoatThreadQueueBackfillClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "setThreadParent")
            }
            let result = try await parents.setThreadParent(threadID: thread.id, parentThreadID: parent.map { HostScopedThreadID.rawThreadID(from: $0.id) })
            guard result.accepted else {
                throw GoatCoreError.rpcFailure(message: ThreadOrganizeCopy.text(
                    "The computer did not accept the move.", "컴퓨터가 이동을 받아들이지 않았습니다."
                ))
            }
        }
    }

    func startThreadOnBranch(_ row: ThreadListRowModel, destinations: ThreadsTabDestinations) async {
        guard let start = destinations.newThreadOnBranch, let branch = row.lifecycle.branch,
              inFlightActionThreadIDs.insert(row.thread.id).inserted else { return }
        defer { inFlightActionThreadIDs.remove(row.thread.id) }
        do {
            try await start(row.thread, branch)
        } catch {
            alert = ThreadsAlert(title: ThreadOrganizeCopy.branchFailed(GoatL10n.activeLocale),
                                 message: GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain))
        }
    }
}

extension ThreadsViewModel {
    /// Saved on this phone.
    var sort: ThreadListSort {
        get { preferences.sort }
        set { preferences.sort = newValue }
    }
}
