import Foundation
import Observation

@Observable
@MainActor
public final class ThreadDetailViewModel {
    public let threadID: String
    public let client: any GoatCoreClientProtocol
    public let renderContract: ThreadFeedRenderContract

    public var draftText: String = ""
    public var sendErrorMessage: String?
    public var isModelPickerPresented: Bool = false
    public var stagedAttachments: [ComposerAttachmentItem] = []
    public var inlineAskDrafts: [String: String] = [:]
    public var scrollState: ThreadScrollAnchorState = ThreadScrollAnchorState()

    public private(set) var isSending: Bool = false
    public private(set) var isStoppingRun: Bool = false
    public private(set) var loadState: ThreadDetailLoadState = .idle
    public private(set) var composerConfig: ComposerConfiguration = ComposerConfiguration()
    public private(set) var outboxEntries: [OutboxMessageEntry] = []
    public private(set) var streamingTailMessageID: String?
    public private(set) var streamingTailText: String = ""

    public init(
        threadID: String,
        client: any GoatCoreClientProtocol,
        renderContract: ThreadFeedRenderContract = .nativeDefault
    ) {
        self.threadID = threadID
        self.client = client
        self.renderContract = renderContract
    }

    /// Switches composer pill corner radius (`27pt` compact / `31pt` multiline) as draft text wraps.
    public var isMultilineDraft: Bool {
        draftText.contains("\n") || draftText.count > 44
    }

    public var composerCornerRadius: CGFloat {
        isMultilineDraft ? GoatTokens.Radius.composerMultiline : GoatTokens.Radius.composerCompact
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
            return detail.isStreamingActive || streamingTailMessageID != nil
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
        loadState = .loading
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID)
            applyLoadedDetail(detail)
        } catch {
            loadState = .failed(error.localizedDescription)
        }
    }

    public func sendDraft() async {
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard (!trimmed.isEmpty || !attachmentsSnapshot.isEmpty), !isSending else { return }

        if isMachineOffline {
            await queueCurrentDraftToOutbox()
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
        let trimmed = draftText.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return }
        sendErrorMessage = nil
        do {
            let entry = try await client.queueOutboxMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachmentsSnapshot
            )
            outboxEntries.append(entry)
            draftText = ""
            stagedAttachments = []
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func retryOutboxEntry(id: String) async {
        sendErrorMessage = nil
        do {
            let sent = try await client.retryOutboxMessage(entryID: id)
            outboxEntries.removeAll { $0.id == id }
            appendMessage(sent)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func cancelOutboxEntry(id: String) async {
        sendErrorMessage = nil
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
        defer { isStoppingRun = false }
        do {
            let detail = try await client.stopThreadRun(threadID: threadID)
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

    public func removeStagedAttachment(id: String) {
        stagedAttachments.removeAll { $0.id == id }
    }

    public func resolveInlineApproval(decisionID: String, action: InboxDecisionAction) async {
        sendErrorMessage = nil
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
        streamingTailMessageID = messageID
        streamingTailText += chunk
        if !scrollState.isPinnedToBottom {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    public func finalizeStreamingTail() {
        streamingTailMessageID = nil
        streamingTailText = ""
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
            streamingTailMessageID = streaming.id
            streamingTailText = streaming.body
        } else {
            streamingTailMessageID = nil
            streamingTailText = ""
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
        }
    }
}
