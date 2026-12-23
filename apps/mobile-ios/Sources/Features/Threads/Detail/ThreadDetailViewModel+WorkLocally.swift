import Foundation

/// "Work locally" on a thread whose worktree is still being set up. The machine cannot move such a thread to another folder:
/// until its worktree is ready it has none (`ThreadCard.resolved_cwd`). So the setup is cancelled and the waiting messages
/// start a new thread in the project folder, as in React Native (`ThreadRouteScreen.tsx` `handleWorkLocally`).
extension ThreadDetailViewModel {
    /// Threads whose messages went on elsewhere, so that opening one again does not offer to start them twice.
    private static var movedThreads: Set<GoatThreadRef> = []
    /// Starts whose answer got lost. Kept beyond the screen, which may be closed and opened again before the next try.
    private static var unansweredStarts: [GoatThreadRef: LocalThreadStart] = [:]

    /// What a new thread would start with. Nil once the thread has work of its own, or when its start is not on this device.
    var waitingMessages: WaitingMessages? {
        guard case .loaded(let detail) = loadState, !detail.hasMoreHistory, detail.feed?.latestRun?.startedAt == nil,
              !detail.messages.contains(where: { $0.role == .assistant }),
              !detail.summary.projectID.isEmpty || detail.summary.projectWorkspaceRoot != nil else { return nil }
        // The queue holds the messages as they were edited and ordered last. The message list keeps the first text.
        let queued = detail.hostQueuedInputs
        let queuedIDs = Set(queued.map(\.inputID))
        let parts = detail.messages.filter { $0.role == .user && $0.localTime == nil && !queuedIDs.contains($0.id) }
            .map { (id: $0.id, text: ThreadUserMessageText.draft($0.body), attachments: $0.attachments) }
            + queued.filter(\.isFromPerson).map { (id: $0.inputID, text: ThreadUserMessageText.draft($0.text), attachments: $0.attachments) }
        let text = parts.map { $0.text.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: "\n\n")
        let attachments = parts.flatMap(\.attachments)
        guard !text.isEmpty || !attachments.isEmpty else { return nil }
        return WaitingMessages(
            // One instruction block at the end, whatever the messages held, or the bubble shows them raw.
            inputIDs: parts.map(\.id), text: ComposerContextSerializer.prepareForSend(text: text).text, attachments: attachments, title: detail.summary.title,
            projectID: detail.summary.projectID, projectRoot: detail.summary.projectWorkspaceRoot
        )
    }

    var canWorkLocally: Bool {
        canUseThreadOpsControl && !isMachineOffline && !Self.movedThreads.contains(ownerRef) && messagesStillWait
    }

    /// Nothing else is about to run the messages, as far as the machine said in this session. A saved page may be out of date.
    private var messagesStillWait: Bool {
        waitingMessages != nil && !isSetupTriedAgain && (opening.client == nil || opening.isFromHost)
    }

    /// The setup failed and was started again. It runs the messages itself once the folder is ready.
    private var isSetupTriedAgain: Bool {
        let failures = setupFailures
        return !failures.isEmpty && !failures.contains { $0.isCurrent && $0.key != workspaceActions.retriedFailure }
    }

    private var setupFailures: [(key: String, isCurrent: Bool)] {
        guard case .loaded(let detail) = loadState else { return [] }
        return (detail.feed?.entries ?? []).compactMap { entry in
            guard case .activity(let activity) = entry, let failure = activity.extras?.preparation else { return nil }
            return ("\(activity.id)@\(activity.createdAt.timeIntervalSince1970)", failure.isCurrent)
        }
    }

    /// The failure the thread waits on now, to tell it from a later one.
    var currentSetupFailure: String? { setupFailures.last { $0.isCurrent }?.key }

    /// Everything that can fail on the way, reading and sending the files, comes before the setup is cancelled.
    func workLocally(cancelling setup: ThreadWorktreeSetupController?, openThread: (GoatThreadRef) -> Void) async {
        let state = workspaceActions, owner = ownerRef
        guard state.running == nil, messagesStillWait, let waiting = waitingMessages else { return }
        state.running = .workLocally
        state.failure = nil
        defer { state.running = nil }
        do {
            let live = try await mobileLiveClient(client)
            // A start whose answer got lost is sent again as it was. The machine knows it and starts nothing twice.
            let start: LocalThreadStart
            if let unanswered = Self.unansweredStarts[owner] {
                start = unanswered
            } else {
                start = try await live.prepareLocalThread(waiting, from: threadID, machineID: machineID, owner: owner, configuration: composerConfig)
            }
            // Sending the files takes a while, and the setup may have been started again on the computer.
            guard messagesStillWait else { return }
            if let setup, setup.heldSnapshot?.phase == .running {
                // The card shows why the setup could not be cancelled.
                guard await setup.cancelSetup(viewModel: self) else { return }
            }
            Self.unansweredStarts[owner] = start
            let ref: GoatThreadRef
            do {
                ref = try await live.startLocalThread(start)
            } catch let refusal as LocalThreadRefusal {
                Self.unansweredStarts[owner] = nil
                throw GoatCoreError.rpcFailure(message: refusal.message)
            }
            Self.unansweredStarts[owner] = nil
            state.leftWorktree = true
            Self.movedThreads.insert(owner)
            openThread(ref)
        } catch {
            if !Self.isCancellation(error) {
                state.failure = (.workLocally, GoatCoreError.userFacingMessage(for: error, fallback: ThreadConversationL10n.localThreadNotStarted))
            }
        }
    }

    private var ownerRef: GoatThreadRef {
        let loaded = if case .loaded(let detail) = loadState { detail.summary.machineID } else { "" }
        return ThreadDetailView.resolvedSentAttachmentThreadRef(threadID: threadID, machineID: machineID, loadedMachineID: loaded)
    }
}
