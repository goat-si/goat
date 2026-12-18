import Foundation
import Observation
import UniformTypeIdentifiers

/// Dedicated observable box isolating streaming text mutations to the leaf streaming view.
@Observable
@MainActor
public final class ThreadStreamingTailStore {
    public var messageID: String?
    public var text: String = ""

    public init() {}
}

@Observable
@MainActor
public final class ThreadDetailViewModel {
    public let threadID: String
    public let machineID: String?
    public let client: any GoatCoreClientProtocol
    public let renderContract: ThreadFeedRenderContract
    public let biometricAuthorizer: any BiometricApprovalAuthorizer
    public let streamingTail = ThreadStreamingTailStore()

    public var draftText: String = ""
    public var sendErrorMessage: String?
    public var isModelPickerPresented: Bool = false
    public var stagedAttachments: [ComposerAttachmentItem] = []
    public var inlineAskDrafts: [String: String] = [:]
    public var scrollState: ThreadScrollAnchorState = ThreadScrollAnchorState()

    public private(set) var isSending: Bool = false
    public private(set) var isStoppingRun: Bool = false
    public private(set) var inFlightOutboxIDs: Set<String> = []
    public private(set) var loadState: ThreadDetailLoadState = .idle
    public private(set) var composerConfig: ComposerConfiguration = ComposerConfiguration()
    public private(set) var outboxEntries: [OutboxMessageEntry] = []

    private var loadGeneration: UInt64 = 0

    public init(
        threadID: String,
        machineID: String? = nil,
        client: any GoatCoreClientProtocol,
        renderContract: ThreadFeedRenderContract = .nativeDefault,
        biometricAuthorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer()
    ) {
        self.threadID = threadID
        self.machineID = machineID
        self.client = client
        self.renderContract = renderContract
        self.biometricAuthorizer = biometricAuthorizer
    }

    /// Composite machine + thread identity used by SwiftUI `.task(id:)` so switching to an identical
    /// `threadID` on another machine always reloads cleanly.
    public var loadTaskKey: String {
        "\(machineID ?? "default")::\(threadID)"
    }

    /// Switches composer pill corner radius (`27pt` compact / `31pt` multiline) as draft text wraps.
    public var isMultilineDraft: Bool {
        draftText.contains("\n") || draftText.count > 44
    }

    public var composerCornerRadius: CGFloat {
        isMultilineDraft ? GoatTokens.Radius.composerMultiline : GoatTokens.Radius.composerCompact
    }

    public var streamingTailMessageID: String? {
        streamingTail.messageID
    }

    public var streamingTailText: String {
        streamingTail.text
    }

    public var messages: [ThreadMessageItem] {
        if case .loaded(let detail) = loadState {
            return detail.messages
        }
        return []
    }

    public var availableModels: [ComposerModelOption] {
        if case .loaded(let detail) = loadState {
            return detail.availableModels
        }
        return []
    }

    public var isStreamingActive: Bool {
        if case .loaded(let detail) = loadState {
            return detail.isStreamingActive || streamingTail.messageID != nil
        }
        return false
    }

    public var isMachineOffline: Bool {
        if case .loaded(let detail) = loadState {
            return detail.isMachineOffline
        }
        return false
    }

    public var canSendDraft: Bool {
        (!draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !stagedAttachments.isEmpty) && !isSending
    }

    /// Active `@mention` or `/slash` token at the end of the composer draft.
    public var activeAutocompleteToken: (trigger: ComposerAutocompleteTrigger, query: String)? {
        guard let lastWord = draftText.split(whereSeparator: { $0.isWhitespace }).last else {
            return nil
        }
        guard !draftText.hasSuffix(" "), !draftText.hasSuffix("\n") else {
            return nil
        }
        if lastWord.hasPrefix("@") {
            return (.mention, String(lastWord.dropFirst()))
        }
        if lastWord.hasPrefix("/") {
            return (.slash, String(lastWord.dropFirst()))
        }
        return nil
    }

    public var autocompleteSuggestions: [ComposerAutocompleteItem] {
        guard let token = activeAutocompleteToken, case .loaded(let detail) = loadState else {
            return []
        }
        return detail.autocompleteItems.filter { item in
            guard item.trigger == token.trigger else { return false }
            if token.query.isEmpty { return true }
            return item.title.localizedCaseInsensitiveContains(token.query)
                || item.subtitle.localizedCaseInsensitiveContains(token.query)
        }
    }

    public func applyAutocompleteItem(_ item: ComposerAutocompleteItem) {
        let triggerChar: Character = item.trigger == .mention ? "@" : "/"
        if let range = draftText.range(of: String(triggerChar), options: .backwards) {
            draftText.replaceSubrange(range.lowerBound..<draftText.endIndex, with: item.insertText)
        } else {
            draftText += item.insertText
        }
    }

    public func load() async {
        loadGeneration &+= 1
        let gen = loadGeneration
        loadState = .loading
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID)
            guard gen == loadGeneration else { return }
            applyLoadedDetail(detail)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func sendDraft() async {
        guard !isSending else { return }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return }

        if isMachineOffline {
            await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
            return
        }

        isSending = true
        sendErrorMessage = nil
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        do {
            let appended = try await client.sendMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachmentsSnapshot,
                configuration: composerConfig
            )
            appendMessage(appended)
        } catch GoatCoreError.environmentOffline {
            do {
                let queued = try await client.queueOutboxMessage(
                    threadID: threadID,
                    text: trimmed,
                    attachments: attachmentsSnapshot
                )
                outboxEntries.append(queued)
                sendErrorMessage = "Host offline. Queued in outbox for retry."
            } catch {
                restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
            }
        } catch {
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
        }
    }

    public func queueCurrentDraftToOutbox() async {
        guard !isSending else { return }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return }
        await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
    }

    private func enqueueSnapshotToOutbox(
        rawDraft: String,
        trimmed: String,
        attachments: [ComposerAttachmentItem]
    ) async {
        isSending = true
        sendErrorMessage = nil
        // Clear draft & attachments BEFORE suspending so newer edits typed mid-flight are never wiped.
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        do {
            let entry = try await client.queueOutboxMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachments
            )
            outboxEntries.append(entry)
        } catch {
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachments, error: error)
        }
    }

    public func retryOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        do {
            let sent = try await client.retryOutboxMessage(entryID: id)
            outboxEntries.removeAll { $0.id == id }
            appendMessage(sent)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func cancelOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        do {
            try await client.cancelOutboxMessage(entryID: id)
            outboxEntries.removeAll { $0.id == id }
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func stopActiveRun() async {
        guard !isStoppingRun else { return }
        isStoppingRun = true
        loadGeneration &+= 1
        let gen = loadGeneration
        defer { isStoppingRun = false }
        do {
            let detail = try await client.stopThreadRun(threadID: threadID)
            guard gen == loadGeneration else { return }
            applyLoadedDetail(detail)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func updateComposerConfiguration(_ next: ComposerConfiguration) async {
        do {
            let saved = try await client.updateComposerConfiguration(threadID: threadID, configuration: next)
            composerConfig = saved
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func addStagedAttachment(_ attachment: ComposerAttachmentItem) {
        guard !stagedAttachments.contains(where: { $0.id == attachment.id }) else { return }
        stagedAttachments.append(attachment)
    }

    /// Validates and stages real files picked via `.fileImporter` (never fabricates placeholder files).
    public func stageImportedFileURLs(_ urls: [URL]) {
        sendErrorMessage = nil
        for url in urls {
            let didAccess = url.startAccessingSecurityScopedResource()
            defer {
                if didAccess {
                    url.stopAccessingSecurityScopedResource()
                }
            }
            guard url.isFileURL else {
                sendErrorMessage = "Only local files can be attached."
                continue
            }
            let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentTypeKey, .isRegularFileKey])
            guard values?.isRegularFile != false else {
                sendErrorMessage = "Folders cannot be attached directly."
                continue
            }
            let byteSize = Int64(values?.fileSize ?? 0)
            let mimeType = values?.contentType?.preferredMIMEType ?? "application/octet-stream"
            let item = ComposerAttachmentItem(
                id: "att-\(url.lastPathComponent)-\(byteSize)-\(url.path.hashValue)",
                fileName: url.lastPathComponent,
                mimeType: mimeType,
                sizeLabel: StorageCacheBreakdown.formatBytes(byteSize),
                localURI: url.absoluteString
            )
            addStagedAttachment(item)
        }
    }

    public func removeStagedAttachment(id: String) {
        stagedAttachments.removeAll { $0.id == id }
    }

    public func resolveInlineApproval(decisionID: String, action: InboxDecisionAction) async {
        sendErrorMessage = nil
        let matchingApproval = messages.compactMap(\.inlineApproval).first { $0.decisionID == decisionID }
        if action == .approve, (matchingApproval?.requiresBiometricApproval ?? false) {
            let outcome = await biometricAuthorizer.authorizeApproval(
                reason: "Authenticate to approve: \(matchingApproval?.title ?? "Protected action")"
            )
            switch outcome {
            case .authorized:
                break
            case .cancelled:
                sendErrorMessage = "Biometric approval cancelled."
                return
            case .denied(let reason), .unavailable(let reason):
                sendErrorMessage = reason
                return
            }
        }
        do {
            try await client.resolveDecision(decisionID: decisionID, action: action)
            await load()
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func answerInlineAsk(decisionID: String, answer: String) async {
        let trimmed = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        sendErrorMessage = nil
        do {
            try await client.answerDecision(decisionID: decisionID, answer: trimmed)
            inlineAskDrafts.removeValue(forKey: decisionID)
            await load()
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    // MARK: - Leaf Streaming & Scroll Anchor Control

    public func appendStreamingChunk(_ chunk: String, for messageID: String) {
        if streamingTail.messageID != messageID {
            streamingTail.messageID = messageID
            streamingTail.text = chunk
        } else {
            streamingTail.text += chunk
        }
        if !scrollState.isPinnedToBottom {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    public func finalizeStreamingTail() {
        if let activeID = streamingTail.messageID,
           !streamingTail.text.isEmpty,
           case .loaded(let existing) = loadState {
            let committedText = streamingTail.text
            let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
                guard msg.id == activeID else { return msg }
                return ThreadMessageItem(
                    id: msg.id,
                    role: msg.role,
                    authorLabel: msg.authorLabel,
                    body: committedText,
                    timestampLabel: msg.timestampLabel,
                    isStreaming: false,
                    toolCalls: msg.toolCalls,
                    diffPreview: msg.diffPreview,
                    inlineApproval: msg.inlineApproval,
                    askRequest: msg.askRequest
                )
            }
            loadState = .loaded(
                ThreadDetailSnapshot(
                    summary: existing.summary,
                    messages: updatedMessages,
                    activeModelLabel: existing.activeModelLabel,
                    composerConfig: composerConfig,
                    availableModels: existing.availableModels,
                    autocompleteItems: existing.autocompleteItems,
                    outboxEntries: outboxEntries,
                    isStreamingActive: false,
                    isMachineOffline: existing.isMachineOffline
                )
            )
        }
        streamingTail.messageID = nil
        streamingTail.text = ""
    }

    public func updateScrollPinnedToBottom(_ isPinned: Bool) {
        scrollState.isPinnedToBottom = isPinned
        if isPinned {
            scrollState.unreadWhileDetachedCount = 0
        }
    }

    public func updateScrollDragging(_ isDragging: Bool) {
        scrollState.isUserDragging = isDragging
    }

    public func markJumpedToBottom() {
        scrollState.isPinnedToBottom = true
        scrollState.unreadWhileDetachedCount = 0
    }

    private func applyLoadedDetail(_ detail: ThreadDetailSnapshot) {
        loadState = .loaded(detail)
        composerConfig = detail.composerConfig
        outboxEntries = detail.outboxEntries
        if let streaming = detail.messages.last(where: \.isStreaming) {
            streamingTail.messageID = streaming.id
            streamingTail.text = streaming.body
        } else {
            streamingTail.messageID = nil
            streamingTail.text = ""
        }
    }

    private func appendMessage(_ message: ThreadMessageItem) {
        if case .loaded(let existing) = loadState {
            let updated = ThreadDetailSnapshot(
                summary: existing.summary,
                messages: existing.messages + [message],
                activeModelLabel: composerConfig.modelLabel,
                composerConfig: composerConfig,
                availableModels: existing.availableModels,
                autocompleteItems: existing.autocompleteItems,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                isMachineOffline: existing.isMachineOffline
            )
            loadState = .loaded(updated)
            if !scrollState.isPinnedToBottom {
                scrollState.unreadWhileDetachedCount += 1
            }
        }
    }

    private func restoreFailedDraft(
        rawDraft: String,
        attachments: [ComposerAttachmentItem],
        error: any Error
    ) {
        sendErrorMessage = error.localizedDescription
        if draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            draftText = rawDraft
        } else {
            draftText = "\(rawDraft)\n\(draftText)"
        }
        if stagedAttachments.isEmpty {
            stagedAttachments = attachments
        } else {
            for att in attachments where !stagedAttachments.contains(where: { $0.id == att.id }) {
                stagedAttachments.insert(att, at: 0)
            }
        }
    }
}
