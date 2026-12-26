import Foundation
#if canImport(UIKit)
import UIKit
#endif

extension ThreadsPlatformEffects {
    public static let system = ThreadsPlatformEffects(
        copy: { value in
            #if canImport(UIKit)
            UIPasteboard.general.string = value
            #endif
        },
        lightImpact: {
            #if canImport(UIKit)
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            #endif
        }
    )
}

/// Row actions with RN's failure titles (`useThreadListActions.ts:94-120,443-741`).
extension ThreadsViewModel {
    /// RN `threadChipCopyTarget` text: `[title](goat-context://v1/thread/thread_<id>)`, label sanitized to 200 characters.
    public static func threadReference(for thread: ThreadSummary) -> String {
        let collapsed = thread.title
            .replacingOccurrences(of: #"[\[\]\\\r\n]"#, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespaces)
        let label = String(collapsed.prefix(200))
        return "[\(label.isEmpty ? "thread" : label)](goat-context://v1/thread/thread_\(thread.id))"
    }

    /// RN `threadDeletionMessage` (`useThreadListActions.ts:255-287`).
    public func deletionMessage(for thread: ThreadSummary) -> String {
        let title = GoatThreadTitle.display(thread.title)
        let life = lifecycle.lifecycle(for: thread.id)
        if let machine = life.remoteMachineName {
            guard !machine.trimmingCharacters(in: .whitespaces).isEmpty else {
                return GoatL10n.sourceText("“\(title)” is deleted on its machine. Only its machine can restore it, from its Recently deleted list if it keeps one.")
            }
            return GoatL10n.sourceText("“\(title)” is deleted on \(machine). Only \(machine) can restore it, from its Recently deleted list if it keeps one.")
        }
        switch lifecycle.softDeleteReceipts[thread.machineID] {
        case false?:
            return GoatL10n.sourceText("“\(title)” and its conversation history are deleted permanently.")
        case true?:
            return GoatL10n.sourceText("“\(title)” moves to Recently deleted. You can restore it for 7 days from Settings › Archived threads on this phone.")
        case nil:
            return GoatL10n.sourceText("“\(title)” may be deleted permanently: the paired host has not said whether it keeps deleted threads for 7 days.")
        }
    }

    public func perform(
        _ action: ThreadRowAction,
        on row: ThreadListRowModel,
        client: any GoatCoreClientProtocol,
        destinations: ThreadsTabDestinations,
        refresh: @escaping @MainActor () async -> Void
    ) async {
        let thread = row.thread
        let list = ThreadListClientResolver.resolve(client)
        let generation = beginAction(on: thread.id, action)
        let sequence = lastActionSequence
        switch action {
        case .copyThread:
            effects.copy(Self.threadReference(for: thread))
            effects.lightImpact()
        case .copyThreadID:
            effects.copy(thread.id)
            effects.lightImpact()
        case .rename:
            renameText = thread.title
            renameTarget = thread
        case .delete:
            deleteTarget = thread
        case .customSnooze:
            customSnoozeTarget = thread
        case .arrange:
            destinations.arrangeThreads?()
        case .newThreadOnBranch:
            await startThreadOnBranch(row, destinations: destinations)
        case .moveUnderThread:
            threadGroups.parentPickerThread = thread
        case .moveToProject:
            threadGroups.projectMoveThread = thread
        case .moveToTopLevel:
            await setThreadParent(thread, to: nil, client: client, refresh: refresh)
        case .setGroupMembership(let groupID, let included):
            if included {
                await threadGroups.move(thread, intoGroup: groupID, client: client)
            } else if let group = threadGroups.allGroups.first(where: { $0.groupID == groupID }) {
                await threadGroups.setThreadMembership(thread: thread, in: group, included: false, client: client)
            }
        case .newGroupWithThread:
            guard let environmentID = threadGroups.groupEnvironmentID(for: thread, client: client) else { return }
            threadGroups.promptForNewGroup(environmentID: environmentID, thread: thread)
        case .archive:
            // RN `useThreadListActions.ts:192-198`: block archiving a working thread before sending RPC.
            if thread.status == .working || thread.runState == .running {
                alert = ThreadsAlert(
                    title: GoatL10n.sourceText("Could not archive thread"),
                    message: GoatL10n.sourceText("This thread is working. Interrupt it first, then try again.")
                )
                return
            }
            guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
            defer { inFlightActionThreadIDs.remove(thread.id) }
            await run(GoatL10n.sourceText("Could not archive thread"), refresh) { _ = try await client.setThreadArchived(threadID: thread.id, isArchived: true) }
        case .pin:
            guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
            defer { inFlightActionThreadIDs.remove(thread.id) }
            await run(GoatL10n.sourceText("Could not pin thread"), refresh) { _ = try await client.setThreadPinned(threadID: thread.id, isPinned: true) }
        case .unpin:
            guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
            defer { inFlightActionThreadIDs.remove(thread.id) }
            if await run(GoatL10n.sourceText("Could not unpin thread"), refresh, { _ = try await client.setThreadPinned(threadID: thread.id, isPinned: false) }) {
                showUndo(ThreadsUndoNotice(kind: .unpinned, threadID: thread.id, restorePin: true, restoreSnooze: nil),
                         generation: generation, sequence: sequence)
            }
        case .fork(let newWorktree):
            await fork(thread, newWorktree: newWorktree, client: client, destinations: destinations, refresh: refresh)
        case .stop:
            // A full swipe fires at once, so Stop asks first, as Delete does.
            stopTarget = thread
        case .settle:
            guard let list else { return }
            guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
            defer { inFlightActionThreadIDs.remove(thread.id) }
            let snoozedUntil = row.lifecycle.snoozedUntil.flatMap { $0 > now() ? $0 : nil }
            if await run(GoatL10n.sourceText("Could not settle thread"), refresh, { try await list.settleThread(threadID: thread.id) }) {
                showUndo(ThreadsUndoNotice(kind: .settled, threadID: thread.id, restorePin: thread.isPinned,
                                           restoreSnooze: snoozedUntil), generation: generation, sequence: sequence)
            }
        case .unsettle:
            guard let list else { return }
            guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
            defer { inFlightActionThreadIDs.remove(thread.id) }
            await run(GoatL10n.sourceText("Could not un-settle thread"), refresh) { try await list.unsettleThread(threadID: thread.id) }
        case .snooze, .snoozeFor:
            guard let until = action.snoozeUntil(now: now()) else { return }
            await snooze(thread, until: until, client: client, refresh: refresh, claim: (generation, sequence))
        case .unsnooze:
            guard let list else { return }
            guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
            defer { inFlightActionThreadIDs.remove(thread.id) }
            await run(GoatL10n.sourceText("Could not wake thread"), refresh) { try await list.unsnoozeThread(threadID: thread.id) }
        case .markRead:
            // RN `handleMarkRemoteRead`: at the wake while it is still ahead of now, else now (`thread-list-v2-items.tsx:570-581`).
            let visitedAt = row.lifecycle.wokeAt.flatMap { $0 > now() ? $0 : nil }
            await markRead(thread, visitedAt: visitedAt, client: client, refresh: refresh)
        case .dismissWoke:
            // RN `handleAcknowledgeWoke` visits at the wake, so a later completion stays unread (`:562-569`).
            guard let wokeAt = row.lifecycle.wokeAt else { return }
            await markRead(thread, visitedAt: wokeAt, client: client, refresh: refresh)
        case .markUnread:
            guard let list else { return }
            await run(GoatL10n.sourceText("Could not mark thread unread"), refresh) { try await list.markThreadUnread(threadID: thread.id) }
        case .moveUp, .moveDown:
            guard let list else { return }
            let direction: ThreadListMoveDirection = action == .moveUp ? .up : .down
            await run(GoatL10n.sourceText("Could not move thread"), refresh) { try await list.moveThread(threadID: thread.id, direction: direction) }
        case .regenerateTitle:
            guard let list else { return }
            guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
            defer { inFlightActionThreadIDs.remove(thread.id) }
            await run(GoatL10n.sourceText("Could not regenerate title"), refresh) { try await list.regenerateThreadTitle(threadID: thread.id) }
        case .turnIntoProject:
            guard let list else { return }
            await run(GoatL10n.sourceText("Could not turn thread into a project"), refresh) { try await list.turnThreadIntoProject(threadID: thread.id) }
        case .autoSettle(let enabled):
            guard let list else { return }
            await run(GoatL10n.sourceText("Could not update auto-settle"), refresh) { try await list.setThreadAutoSettle(threadID: thread.id, enabled: enabled) }
        }
    }

    public func snooze(_ thread: ThreadSummary, until: Date, client: any GoatCoreClientProtocol,
                       refresh: @escaping @MainActor () async -> Void, claim: (UInt64, UInt64)? = nil) async {
        guard let list = ThreadListClientResolver.resolve(client) else { return }
        let generation = claim?.0 ?? beginAction(on: thread.id, .snooze(until: until))
        let sequence = claim?.1 ?? lastActionSequence
        // Not `until <= now()`: the macOS 27.2 / iOS 27 Foundation runtime lacks the weakly linked `Date.<=` that
        // the 27.2 SDK declares, so that call jumps to address 0 (seen as a SIGSEGV in swift test on this host).
        if !(until > now()) {
            alert = ThreadsAlert(title: GoatL10n.sourceText("Could not snooze thread"), message: GoatL10n.sourceText("That snooze time has passed. Choose another time."))
            return
        }
        guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
        defer { inFlightActionThreadIDs.remove(thread.id) }
        if await run(GoatL10n.sourceText("Could not snooze thread"), refresh, { try await list.snoozeThread(threadID: thread.id, until: until) }) {
            showUndo(ThreadsUndoNotice(kind: .snoozed, threadID: thread.id, restorePin: false, restoreSnooze: nil),
                     generation: generation, sequence: sequence)
        }
    }

    /// RN `renameThread`: empty is rejected, an unchanged title does nothing.
    /// Takes the thread and the typed title: the alert clears `renameTarget` before its button's task runs.
    public func commitRename(_ thread: ThreadSummary, title typed: String, client: any GoatCoreClientProtocol,
                             refresh: @escaping @MainActor () async -> Void) async {
        renameTarget = nil
        let title = typed.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !title.isEmpty else {
            alert = ThreadsAlert(title: GoatL10n.sourceText("Could not rename thread"), message: GoatL10n.sourceText("Thread title cannot be empty."))
            return
        }
        guard title != thread.title, let list = ThreadListClientResolver.resolve(client) else { return }
        await run(GoatL10n.sourceText("Could not rename thread"), refresh) { try await list.renameThread(threadID: thread.id, title: title) }
    }

    /// Takes the thread the dialog named: the dialog clears `deleteTarget` before its button's task runs.
    public func confirmDelete(_ thread: ThreadSummary, client: any GoatCoreClientProtocol,
                              refresh: @escaping @MainActor () async -> Void) async {
        guard let list = ThreadListClientResolver.resolve(client) else { return }
        deleteTarget = nil
        guard inFlightActionThreadIDs.insert(thread.id).inserted else { return }
        defer { inFlightActionThreadIDs.remove(thread.id) }
        let generation = beginAction(on: thread.id, .archive)
        let sequence = lastActionSequence
        // Another machine's thread can only be restored there, and a host without receipts deletes for good.
        let isRestorable = !lifecycle.lifecycle(for: thread.id).isRemote && lifecycle.softDeleteReceipts[thread.machineID] == true
            && client is any GoatGroupsAttentionAndExtendedRpcsProtocol
        let isDeleted = await run(GoatL10n.sourceText("Could not delete thread"), refresh) { try await list.deleteThread(threadID: thread.id) }
        guard isDeleted, isRestorable else { return }
        var notice = ThreadsUndoNotice(kind: .deleted, threadID: thread.id, restorePin: false, restoreSnooze: nil)
        notice.receiptEnvironmentID = thread.machineID
        showUndo(notice, generation: generation, sequence: sequence)
    }

    /// Stops the run of the thread the dialog named, which it clears before this task runs.
    public func confirmStop(_ thread: ThreadSummary, client: any GoatCoreClientProtocol,
                            refresh: @escaping @MainActor () async -> Void) async {
        stopTarget = nil
        await run(GoatL10n.sourceText("Stop thread"), refresh) { _ = try await client.stopThreadRun(threadID: thread.id) }
    }

    /// Restores the thread's newest delete receipt (Web `showThreadDeletedUndoToast`).
    private func restoreDeleted(_ notice: ThreadsUndoNotice, client: any GoatCoreClientProtocol) async throws {
        guard let host = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else { return }
        let rawID = HostScopedThreadID.rawThreadID(from: notice.threadID)
        let receipt = try await host.listDeleteReceipts(environmentID: notice.receiptEnvironmentID)
            .filter { HostScopedThreadID.rawThreadID(from: $0.threadID) == rawID && $0.restoredAt == nil }
            .max { $0.deletedAt < $1.deletedAt }
        guard let receipt else {
            throw GoatCoreError.rpcFailure(message: ThreadOrganizeCopy.text(
                "This thread is no longer in Recently deleted.", "이 스레드가 최근 삭제된 항목에 없습니다."
            ))
        }
        _ = try await host.restoreDeletedThread(environmentID: notice.receiptEnvironmentID, receiptID: receipt.receiptID)
    }

    /// Undo restores what the action changed (RN `planThreadUndo`): un-settle, then pin and snooze again.
    public func undo(client: any GoatCoreClientProtocol, refresh: @escaping @MainActor () async -> Void) async {
        guard let notice = undoNotice else { return }
        undoNotice = nil
        let list = ThreadListClientResolver.resolve(client)
        await run(GoatL10n.sourceText("Could not undo thread action"), refresh) {
            switch notice.kind {
            case .settled:
                guard let list else { return }
                try await list.unsettleThread(threadID: notice.threadID)
                if notice.restorePin { _ = try await client.setThreadPinned(threadID: notice.threadID, isPinned: true) }
                if let until = notice.restoreSnooze, until > now() {
                    try await list.snoozeThread(threadID: notice.threadID, until: until)
                }
            case .snoozed:
                guard let list else { return }
                try await list.unsnoozeThread(threadID: notice.threadID)
            case .unpinned:
                _ = try await client.setThreadPinned(threadID: notice.threadID, isPinned: true)
            case .deleted:
                try await restoreDeleted(notice, client: client)
            }
        }
    }

    /// A thread-changing action retires that thread's undo notice and outdates slower earlier actions.
    func beginAction(on threadID: String, _ action: ThreadRowAction) -> UInt64 {
        switch action {
        case .copyThread, .copyThreadID, .rename, .delete, .customSnooze, .arrange, .newThreadOnBranch,
             .moveUnderThread, .moveToProject, .setGroupMembership, .newGroupWithThread, .fork:
            return actionGenerations[threadID, default: 0]
        default:
            let next = actionGenerations[threadID, default: 0] &+ 1
            actionGenerations[threadID] = next
            lastActionSequence &+= 1
            if undoNotice?.threadID == threadID { undoNotice = nil }
            return next
        }
    }

    @discardableResult
    func run(_ failureTitle: String, _ refresh: @escaping @MainActor () async -> Void,
             _ body: () async throws -> Void) async -> Bool {
        do {
            try await body()
            effects.lightImpact()
            await refresh()
            return true
        } catch {
            let message = GoatCoreError.userFacingMessage(for: error, fallback: ThreadOrganizeCopy.tryAgain)
            alert = ThreadsAlert(title: failureTitle, message: message)
            return false
        }
    }
}
