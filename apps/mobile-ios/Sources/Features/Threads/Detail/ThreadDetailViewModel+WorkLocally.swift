import Foundation

/// "Work locally" on a thread whose worktree is still being set up. The machine cannot move such a thread to another folder:
/// until its worktree is ready it has none (`ThreadCard.resolved_cwd`). So the setup is cancelled and the waiting messages
/// start a new thread in the project folder, as in React Native (`ThreadRouteScreen.tsx` `handleWorkLocally`).
extension ThreadDetailViewModel {
    /// Which starts were sent and which threads went on elsewhere. On disk, so a restart does not start messages twice.
    static var workLocallyJournal = ThreadWorkLocallyJournal.shared

    /// What a new thread would start with. Nil once the thread has work of its own, or when its start is not on this device.
    var waitingMessages: WaitingMessages? {
        guard case .loaded(let detail) = loadState, !detail.hasMoreHistory, detail.feed?.latestRun?.startedAt == nil,
              !detail.messages.contains(where: { $0.role == .assistant }),
              !detail.summary.projectID.isEmpty || detail.summary.projectWorkspaceRoot != nil else { return nil }
        // The queue holds the messages as they were edited and ordered last. The message list keeps the first text.
        let queued = detail.hostQueuedInputs
        let queuedIDs = Set(queued.map(\.inputID))
        let parts = detail.messages.filter { $0.role == .user && $0.localTime == nil && !queuedIDs.contains($0.id) }
            .map { (id: $0.id, text: $0.quotedText.writingQuote(above: ThreadUserMessageText.draft($0.quotedText.body)), attachments: $0.attachments) }
            + queued.filter(\.isFromPerson).map {
                (id: $0.inputID, text: $0.quotedText.writingQuote(above: ThreadUserMessageText.draft($0.quotedText.body)), attachments: $0.attachments)
            }
        let text = parts.map { $0.text.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: "\n\n")
        let attachments = parts.flatMap(\.attachments)
        guard !text.isEmpty || !attachments.isEmpty else { return nil }
        return WaitingMessages(
            inputIDs: parts.map(\.id), text: text, attachments: attachments, title: detail.summary.title,
            projectID: detail.summary.projectID, projectRoot: detail.summary.projectWorkspaceRoot
        )
    }

    var canWorkLocally: Bool {
        canUseThreadOpsControl && !isMachineOffline && !Self.workLocallyJournal.hasMoved(ownerRef) && messagesStillWait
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
    func workLocally(cancelling setup: ThreadWorktreeSetupController?, now: Date = Date(), openThread: (GoatThreadRef) -> Void) async {
        let state = workspaceActions, owner = ownerRef, journal = Self.workLocallyJournal
        guard state.running == nil, messagesStillWait, !journal.hasMoved(owner), var waiting = waitingMessages else { return }
        state.running = .workLocally
        state.failure = nil
        defer { state.running = nil }
        do {
            let live = try await mobileLiveClient(client)
            // A start whose answer got lost is sent again as it was. The machine knows it and starts nothing twice.
            let unanswered = try journal.unanswered(owner)
            if let unanswered, now.timeIntervalSince(unanswered.firstSentAt) > ThreadWorkLocallyJournal.repeatWindow || unanswered.firstSentAt > now {
                // The machine may have forgotten it by now. The person looks first, and the next tap decides.
                try journal.forget(owner)
                throw GoatCoreError.rpcFailure(message: ThreadDetailCopy.mayHaveStarted())
            }
            let start: LocalThreadStart
            if let known = unanswered?.start {
                start = known
            } else {
                // One instruction block at the end, whatever the messages held, or the bubble shows them raw.
                waiting.text = try ComposerContextWire.prepare(waiting.text).text
                start = try await live.prepareLocalThread(waiting, from: threadID, machineID: machineID, owner: owner, configuration: composerConfig)
            }
            // Sending the files takes a while, and the setup may have been started again on the computer.
            guard messagesStillWait else { return }
            if let setup, setup.heldSnapshot?.phase == .running {
                // The card shows why the setup could not be cancelled.
                guard await setup.cancelSetup(viewModel: self) else { return }
            }
            // On disk before it leaves. If that fails, nothing starts.
            if unanswered == nil { try journal.willSend(start, for: owner, now: now) }
            let ref: GoatThreadRef
            do {
                ref = try await live.startLocalThread(start)
            } catch let refusal as LocalThreadRefusal {
                // A repeat that did not reach the machine leaves open what the first one did.
                if unanswered == nil || !refusal.isUnreachable { try journal.forget(owner) }
                throw GoatCoreError.rpcFailure(message: refusal.message)
            }
            state.leftWorktree = true
            do { try journal.moved(owner) } catch { GoatCoreLog.warning("The started local thread could not be recorded: \(error)") }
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

extension ThreadDetailView {
    nonisolated static func resolvedSentAttachmentThreadRef(
        threadID: String,
        machineID: String?,
        loadedMachineID: String
    ) -> GoatThreadRef {
        let trimmedThreadID = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        let parsedScope = HostScopedThreadID.parse(trimmedThreadID)
        let rawID = parsedScope?.threadID ?? trimmedThreadID
        if rawID.hasPrefix("goat2-remote:") {
            let rest = rawID.dropFirst("goat2-remote:".count)
            if let colon = rest.firstIndex(of: ":") {
                let rawNode = String(rest[..<colon])
                let nodeID = (rawNode.removingPercentEncoding ?? rawNode).trimmingCharacters(in: .whitespacesAndNewlines)
                let innerID = String(rest[rest.index(after: colon)...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !nodeID.isEmpty, !innerID.isEmpty {
                    return GoatThreadRef(environmentId: nodeID, threadId: innerID)
                }
            }
        }
        if let scopedEnv = parsedScope?.environmentID, !scopedEnv.isEmpty {
            return GoatThreadRef(environmentId: scopedEnv, threadId: trimmedThreadID)
        }
        let explicitEnv = machineID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedEnv = (explicitEnv?.isEmpty == false ? explicitEnv! : loadedMachineID.trimmingCharacters(in: .whitespacesAndNewlines))
        return GoatThreadRef(environmentId: resolvedEnv, threadId: trimmedThreadID)
    }
}
