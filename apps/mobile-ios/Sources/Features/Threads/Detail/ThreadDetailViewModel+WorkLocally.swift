import Foundation

/// "Work locally" on a thread whose worktree is still being set up. The machine cannot move such a thread to another folder:
/// until its worktree is ready it has none (`ThreadCard.resolved_cwd`). So the setup is cancelled and the waiting messages
/// start a new thread in the project folder, as in React Native (`ThreadRouteScreen.tsx` `handleWorkLocally`).
extension ThreadDetailViewModel {
    struct WaitingMessages: Equatable {
        var text: String
        var attachments: [ThreadMessageAttachment]
        var projectID: String
        var projectRoot: String?
    }

    /// What a new thread would start with. Nil once the thread has work of its own, or when its start is not on this device.
    var waitingMessages: WaitingMessages? {
        guard case .loaded(let detail) = loadState, !detail.hasMoreHistory, detail.feed?.latestRun?.startedAt == nil,
              !detail.messages.contains(where: { $0.role == .assistant }),
              !detail.summary.projectID.isEmpty || detail.summary.projectWorkspaceRoot != nil else { return nil }
        let sent = detail.messages.filter { $0.role == .user && $0.localTime == nil }
        let shown = Set(sent.map(\.id))
        let queued = detail.hostQueuedInputs.filter { $0.isFromPerson && !shown.contains($0.inputID) }
        let text = (sent.map(\.body) + queued.map(\.text)).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        let attachments = sent.flatMap(\.attachments) + queued.flatMap(\.attachments)
        guard !text.isEmpty || !attachments.isEmpty else { return nil }
        return WaitingMessages(
            text: text.joined(separator: "\n\n"), attachments: attachments, projectID: detail.summary.projectID,
            projectRoot: detail.summary.projectWorkspaceRoot
        )
    }

    var canWorkLocally: Bool { canUseThreadOpsControl && !isMachineOffline && waitingMessages != nil }

    /// The files are read before the setup is cancelled, so a file that cannot be read changes nothing.
    func workLocally(cancelling setup: ThreadWorktreeSetupController?, openThread: (GoatThreadRef) -> Void) async {
        let state = workspaceActions
        guard state.running == nil, let waiting = waitingMessages else { return }
        state.running = .workLocally
        state.failure = nil
        defer { state.running = nil }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("goat-work-locally-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        do {
            let files = try await download(waiting.attachments, into: folder)
            if let setup, setup.heldSnapshot?.phase == .running {
                // The card shows why the setup could not be cancelled.
                guard await setup.cancelSetup(viewModel: self) else { return }
            }
            let ref = try await startLocalThread(waiting, files: files, ids: state.localThread ?? .init())
            state.localThread = nil
            state.leftWorktree = true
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

    /// A file of a sent message belongs to its thread on the machine, so the new thread needs its own copy.
    private func download(_ attachments: [ThreadMessageAttachment], into folder: URL) async throws -> [ComposerAttachmentItem] {
        guard !attachments.isEmpty else { return [] }
        let thread = ownerRef
        guard let loader = SentAttachmentAccess.loader(client, for: thread) else {
            throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.localThreadNotStarted)
        }
        var files: [ComposerAttachmentItem] = []
        for (index, attachment) in attachments.enumerated() {
            let data = try await loader.loadSentAttachment(thread: thread, attachment: attachment)
            let place = folder.appendingPathComponent("\(index)", isDirectory: true)
            try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
            let name = (attachment.name as NSString).lastPathComponent
            let file = place.appendingPathComponent(name.isEmpty || name == "/" || name == ".." ? "file" : name)
            try data.write(to: file)
            files.append(ComposerAttachmentItem(
                id: UUID().uuidString, fileName: attachment.name, mimeType: attachment.mimeType,
                sizeLabel: ByteCountFormatter.string(fromByteCount: Int64(data.count), countStyle: .file), localURI: file.absoluteString
            ))
        }
        return files
    }

    /// The ids stay for the next try when the answer got lost, so that one thread starts and not two.
    private func startLocalThread(_ waiting: WaitingMessages, files: [ComposerAttachmentItem], ids: LocalThreadIDs) async throws -> GoatThreadRef {
        let state = workspaceActions
        state.localThread = ids
        let owner = ownerRef.environmentId, fleet = client as? any GoatCoreNewTaskFleetClient
        do {
            guard let fleet, let target = fleet.fleetTarget(environmentId: owner) else {
                return try await client.enqueueNewThread(NewTaskEnqueueRequest(
                    threadId: ids.thread, commandId: ids.command, messageId: ids.message, createdAt: Date(), environmentId: owner,
                    projectId: waiting.projectID, cwd: waiting.projectRoot, workspace: NewTaskWorkspaceSelection(mode: .local),
                    currentCheckoutBranch: nil, configuration: composerConfig, text: waiting.text, attachments: files
                ))
            }
            var uploaded: [NewTaskUploadedAttachment] = []
            for file in files {
                uploaded.append(try await fleet.uploadDraftAttachment(transportEnvironmentId: target.transportEnvironmentId, attachment: file, progress: { _ in }))
            }
            return try await fleet.startFleetThread(NewTaskFleetStartRequest(
                threadId: ids.thread, commandId: ids.command, messageId: ids.message, createdAt: Date(), environmentId: owner,
                transportEnvironmentId: target.transportEnvironmentId, machineLabel: target.machineLabel, projectId: waiting.projectID,
                cwd: waiting.projectRoot, workspace: NewTaskWorkspaceSelection(mode: .local), configuration: composerConfig,
                text: waiting.text, uploadedAttachments: uploaded
            ))
        } catch {
            if Self.isRefusal(error) { state.localThread = nil }
            throw error
        }
    }

    /// The machine answered and started nothing.
    private static func isRefusal(_ error: any Error) -> Bool {
        if let fleet = error as? NewTaskFleetStartError { if case .refused = fleet { return true } else { return false } }
        guard case GoatCoreError.rpcFailure(let message) = error else { return false }
        let text = message.lowercased()
        return !["timed out", "timeout", "no_answer", "unknown_outcome"].contains { text.contains($0) }
    }
}

struct LocalThreadIDs {
    let thread = UUID().uuidString, command = UUID().uuidString, message = UUID().uuidString
}
