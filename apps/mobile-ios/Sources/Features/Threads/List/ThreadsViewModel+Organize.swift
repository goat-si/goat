import Foundation

/// Row context and the moves of Build 22: under a parent, into a group.
extension ThreadsViewModel {
    func rowActionContext(for row: ThreadListRowModel, destinations: ThreadsTabDestinations,
                          client: any GoatCoreClientProtocol) -> ThreadRowActionContext {
        let thread = row.thread
        let store = groupsAndAttention
        var context = ThreadRowActionContext(
            row: row,
            capabilities: lifecycle.capabilities(forMachine: thread.machineID),
            calls: lifecycle.calls,
            presets: lifecycle.presets(forMachine: thread.machineID),
            workingShelfEnabled: preferences.shelves.workingShelfEnabled,
            canOpenArrangement: destinations.arrangeThreads != nil,
            canStartThreadOnBranch: destinations.newThreadOnBranch != nil && ThreadBranchDraft.projectFolder(of: thread) != nil
        )
        // A pinned thread stays in the pinned list whatever its parent, so moving it would show nothing.
        context.canSetParent = client is any GoatThreadQueueBackfillClientProtocol && !thread.isPinned
            && ThreadParentRules.isParentRow(thread)
        context.hasDisplayParent = ThreadParentRules.hasDisplayParent(thread)
        context.groups = store.groupOptions(for: thread, client: client)
        context.canCreateGroup = store.groupEnvironmentID(for: thread, client: client) != nil
        return context
    }

    /// Web `useThreadParent` move: nil puts the thread back at the top level.
    func setThreadParent(_ thread: ThreadSummary, to parent: ThreadSummary?, client: any GoatCoreClientProtocol,
                         refresh: @escaping @MainActor () async -> Void) async {
        guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
        defer { inFlightActionThreadIDs.remove(thread.id) }
        let moved = await run(ThreadOrganizeCopy.moveFailed(GoatL10n.activeLocale), refresh) {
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
        // Unfold the parent, or the thread would seem to have vanished.
        if moved, let parent { revealLaunchGroups([parent.id]) }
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
