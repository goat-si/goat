import Foundation
import Observation
import UniformTypeIdentifiers

/// Scoped observable main-actor bridge mirroring active inline decision mutations per `(machine, thread)`
/// scope so concurrent hosts sharing a `decisionID` never prematurely unlock each other while still
/// disabling controls in `ThreadMessageCardView` when called from `ThreadDetailView`'s 5-arg init.
@Observable
@MainActor
internal final class ThreadDecisionInFlightBridge {
    static let shared = ThreadDecisionInFlightBridge()
    private(set) var activeScopesByDecisionID: [String: Set<String>] = [:]

    private init() {}

    func isDecisionInFlight(_ decisionID: String, scopeKey: String? = nil) -> Bool {
        guard let scopes = activeScopesByDecisionID[decisionID], !scopes.isEmpty else {
            return false
        }
        if let scopeKey {
            return scopes.contains(scopeKey)
        }
        return true
    }

    func begin(_ decisionID: String, scopeKey: String) {
        activeScopesByDecisionID[decisionID, default: []].insert(scopeKey)
    }

    func end(_ decisionID: String, scopeKey: String) {
        guard var scopes = activeScopesByDecisionID[decisionID] else { return }
        scopes.remove(scopeKey)
        if scopes.isEmpty {
            activeScopesByDecisionID.removeValue(forKey: decisionID)
        } else {
            activeScopesByDecisionID[decisionID] = scopes
        }
    }

    /// Decisions the host took but whose thread update has not arrived yet, by scope. They stay locked so a lagging
    /// refresh that still lists the request cannot reopen it for a second submit (RN keeps the request in flight until
    /// the projection drops it, `use-selected-thread-requests.ts:465-468`).
    private(set) var awaitingDecisionIDsByScope: [String: Set<String>] = [:]

    func markAwaitingResolution(_ decisionID: String, scopeKey: String) {
        awaitingDecisionIDsByScope[scopeKey, default: []].insert(decisionID)
    }

    func isAwaitingResolution(_ decisionID: String, scopeKey: String) -> Bool {
        awaitingDecisionIDsByScope[scopeKey]?.contains(decisionID) == true
    }

    /// Releases every awaited decision the thread no longer lists as open.
    func releaseResolved(scopeKey: String, stillOpen: Set<String>) {
        guard let awaiting = awaitingDecisionIDsByScope[scopeKey] else { return }
        let remaining = awaiting.intersection(stillOpen)
        awaitingDecisionIDsByScope[scopeKey] = remaining.isEmpty ? nil : remaining
    }
}

/// Dedicated observable box isolating streaming text mutations and O(1)-amortized incremental
/// markdown block caching to the leaf streaming view (`RENDER-STABILITY-01`, Audit-N2 P0-2).
@Observable
@MainActor
public final class ThreadStreamingTailStore {
    public var messageID: String?
    public var text: String = ""

    /// Incremental state: completed prefix blocks are promoted ONCE and never rescanned on `@MainActor`.
    @ObservationIgnored private var committedBlocks: [MarkdownBlock] = []
    @ObservationIgnored private var tailBuffer: String = ""
    @ObservationIgnored private var tailBlocks: [MarkdownBlock] = []
    @ObservationIgnored private var syncedText: String = ""
    @ObservationIgnored private var isTailDirty: Bool = false
    @ObservationIgnored private var tailIsUnambiguousPlainParagraph: Bool = false
    @ObservationIgnored private var activeLeafRawText: String? = nil
    @ObservationIgnored private var activeBlockquotePrefix: String = ""
    @ObservationIgnored private var activeBlockquoteConsumedLeadingSpace: Bool = false
    @ObservationIgnored private var activeBulletMarkerChar: Character? = nil
    @ObservationIgnored private var activeOpenFence: (char: Character, length: Int, language: String?, code: String)? = nil

    /// The streamed text ends inside a fence that has not closed (RN keeps diagrams as code until `isComplete`).
    /// Committed blocks end on block boundaries, so only the uncommitted tail can hold an open fence.
    public var isInsideOpenFence: Bool {
        activeOpenFence != nil || ThreadRichFenceRoute.endsInsideOpenFence(tailBuffer)
    }

    public init() {}

    /// Pre-parsed markdown blocks for `text`. Lazily reconciles only the active `tailBuffer`
    /// so burst token chunks are coalesced and completed prefix blocks are never rescanned.
    public var renderedBlocks: [MarkdownBlock] {
        if text != syncedText {
            rebuildIncrementalState(from: text)
        } else if isTailDirty {
            reconcileDirtyTail()
        }
        return committedBlocks + tailBlocks
    }

    public func reset(messageID: String?, initialText: String) {
        self.messageID = messageID
        self.text = initialText
        rebuildIncrementalState(from: initialText)
    }

    /// Appends a streaming chunk in O(chunk.count) without rescanning committed prefix history,
    /// preserving raw active-line whitespace (`["- Item ", "two"]` -> `"Item two"`) and never
    /// merging new lines onto prior items (`["- foo\n  ", "- bar"]` -> nested list).
    public func appendChunk(_ chunk: String) {
        guard !chunk.isEmpty else { return }
        if text != syncedText {
            rebuildIncrementalState(from: text)
        }
        text += chunk
        syncedText = text

        let normalizedChunk = chunk.contains("\r\n")
            ? chunk.replacingOccurrences(of: "\r\n", with: "\n")
            : chunk
        let hadTrailingNewline = tailBuffer.hasSuffix("\n")
        tailBuffer += normalizedChunk

        // O(1) fast path #1: active unclosed code fence receiving non-delimiter tokens.
        if var fence = activeOpenFence, !normalizedChunk.contains(fence.char) {
            fence.code += normalizedChunk
            activeOpenFence = fence
            tailBlocks = [.codeBlock(id: committedBlocks.count, language: fence.language, code: fence.code)]
            isTailDirty = false
            return
        }

        let isSameLineNonPipe = !hadTrailingNewline
            && !normalizedChunk.contains("\n")
            && !normalizedChunk.contains("\r")
            && !normalizedChunk.contains("|")

        // O(1) fast path #2: unambiguous plain paragraph (cannot start with #, `, ~, >, -, *, +, _, |, 0-9).
        if tailIsUnambiguousPlainParagraph,
           !normalizedChunk.contains("\n\n"),
           !(hadTrailingNewline && normalizedChunk.hasPrefix("\n")),
           !normalizedChunk.contains("|")
        {
            if isSameLineNonPipe {
                tailBlocks = [.paragraph(id: committedBlocks.count, text: tailBuffer)]
                isTailDirty = false
                return
            }
            let addedLines = normalizedChunk.components(separatedBy: "\n")
            let checkStartIndex = hadTrailingNewline ? 0 : 1
            let newLinesArePlain = addedLines[checkStartIndex...].allSatisfy { line in
                line.isEmpty || MarkdownBlockParser.isUnambiguouslyPlainSingleLine(line)
            }
            if newLinesArePlain && !tailBuffer.hasSuffix("\n\n") {
                tailBlocks = [.paragraph(id: committedBlocks.count, text: tailBuffer)]
                isTailDirty = false
                return
            }
        }

        // O(1) fast path #3: same-line continuation on an already-parsed leaf block whose current raw line
        // actually belongs to that block (activeLeafRawText != nil). Preserves trailing spaces across chunks.
        if isSameLineNonPipe, !isTailDirty, !tailBlocks.isEmpty,
           appendSameLineChunkToLastBlock(normalizedChunk)
        {
            return
        }

        tailIsUnambiguousPlainParagraph = false
        activeLeafRawText = nil
        activeBlockquotePrefix = ""
        activeBlockquoteConsumedLeadingSpace = false
        activeBulletMarkerChar = nil
        activeOpenFence = nil
        isTailDirty = true
    }

    private func appendSameLineChunkToLastBlock(_ chunk: String) -> Bool {
        guard let rawCurrent = activeLeafRawText,
              let lastIndex = tailBlocks.indices.last
        else {
            return false
        }
        let nextRaw = rawCurrent + chunk
        let displayTrimmed = nextRaw.trimmingCharacters(in: .whitespaces)

        switch tailBlocks[lastIndex] {
        case .heading(let id, let level, _):
            activeLeafRawText = nextRaw
            tailBlocks[lastIndex] = .heading(id: id, level: level, text: displayTrimmed)
            return true
        case .bulletList(let id, var items) where !items.isEmpty:
            // Reclassify if a marker-only bullet line can turn into a horizontal rule (e.g. `"- "` + `"- -"`)
            if let marker = activeBulletMarkerChar,
               (marker == "-" || marker == "*"),
               nextRaw.allSatisfy({ $0 == marker || $0 == " " || $0 == "\t" })
            {
                return false
            }
            activeLeafRawText = nextRaw
            items[items.count - 1] = displayTrimmed
            tailBlocks[lastIndex] = .bulletList(id: id, items: items)
            return true
        case .nestedBulletList(let id, var items) where !items.isEmpty:
            if let marker = activeBulletMarkerChar,
               (marker == "-" || marker == "*"),
               nextRaw.allSatisfy({ $0 == marker || $0 == " " || $0 == "\t" })
            {
                return false
            }
            activeLeafRawText = nextRaw
            let last = items[items.count - 1]
            items[items.count - 1] = MarkdownListItem(indentLevel: last.indentLevel, text: displayTrimmed)
            tailBlocks[lastIndex] = .nestedBulletList(id: id, items: items)
            return true
        case .orderedList(let id, let startIndex, var items) where !items.isEmpty:
            activeLeafRawText = nextRaw
            items[items.count - 1] = displayTrimmed
            tailBlocks[lastIndex] = .orderedList(id: id, startIndex: startIndex, items: items)
            return true
        case .nestedOrderedList(let id, var items) where !items.isEmpty:
            activeLeafRawText = nextRaw
            let last = items[items.count - 1]
            items[items.count - 1] = MarkdownOrderedListItem(
                indentLevel: last.indentLevel,
                number: last.number,
                text: displayTrimmed
            )
            tailBlocks[lastIndex] = .nestedOrderedList(id: id, items: items)
            return true
        case .blockquote(let id, _):
            let updatedRaw: String
            if !activeBlockquoteConsumedLeadingSpace && rawCurrent.isEmpty && chunk.hasPrefix(" ") {
                activeBlockquoteConsumedLeadingSpace = true
                updatedRaw = String(chunk.dropFirst())
            } else {
                updatedRaw = nextRaw
            }
            activeLeafRawText = updatedRaw
            let renderedLastLine = updatedRaw.trimmingCharacters(in: .whitespaces)
            tailBlocks[lastIndex] = .blockquote(id: id, text: activeBlockquotePrefix + renderedLastLine)
            return true
        default:
            return false
        }
    }

    private func rebuildIncrementalState(from fullText: String) {
        syncedText = fullText
        activeOpenFence = nil
        activeLeafRawText = nil
        activeBlockquotePrefix = ""
        activeBlockquoteConsumedLeadingSpace = false
        activeBulletMarkerChar = nil
        guard !fullText.isEmpty else {
            committedBlocks = []
            tailBuffer = ""
            tailBlocks = []
            isTailDirty = false
            tailIsUnambiguousPlainParagraph = false
            return
        }
        let (stablePrefix, tail) = MarkdownBlockParser.splitStablePrefixAndTail(fullText)
        committedBlocks = stablePrefix.isEmpty ? [] : MarkdownBlockParser.parseCached(stablePrefix)
        tailBuffer = tail
        parseActiveTailBuffer()
        isTailDirty = false
    }

    /// Promotes any newly completed `\n\n`-delimited blocks out of `tailBuffer` (scanning ONLY
    /// `tailBuffer`, never the full history) and parses only the remaining active tail block.
    private func reconcileDirtyTail() {
        defer { isTailDirty = false }
        activeOpenFence = nil
        activeLeafRawText = nil
        activeBlockquotePrefix = ""
        activeBlockquoteConsumedLeadingSpace = false
        activeBulletMarkerChar = nil
        guard !tailBuffer.isEmpty else {
            tailBlocks = []
            tailIsUnambiguousPlainParagraph = false
            return
        }

        if tailBuffer.contains("\n\n") {
            let (newlyCommitted, remainingTail) = MarkdownBlockParser.splitStablePrefixAndTail(tailBuffer)
            if !newlyCommitted.isEmpty {
                let promoted = MarkdownBlockParser.parse(
                    newlyCommitted,
                    startingBlockID: committedBlocks.count
                )
                committedBlocks.append(contentsOf: promoted)
                tailBuffer = remainingTail
            }
        }

        parseActiveTailBuffer()
    }

    private func parseActiveTailBuffer() {
        activeOpenFence = nil
        activeLeafRawText = nil
        activeBlockquotePrefix = ""
        activeBlockquoteConsumedLeadingSpace = false
        activeBulletMarkerChar = nil
        if tailBuffer.isEmpty {
            tailBlocks = []
            tailIsUnambiguousPlainParagraph = false
            return
        }
        if MarkdownBlockParser.isUnambiguouslyPlainSingleLine(tailBuffer) {
            tailBlocks = [.paragraph(id: committedBlocks.count, text: tailBuffer)]
            tailIsUnambiguousPlainParagraph = true
            return
        }
        if let firstNewline = tailBuffer.firstIndex(of: "\n") {
            let firstLine = String(tailBuffer[..<firstNewline])
            if let fence = MarkdownBlockParser.parseOpeningFence(firstLine) {
                let afterFirst = String(tailBuffer[tailBuffer.index(after: firstNewline)...])
                let bodyLines = afterFirst.components(separatedBy: "\n")
                let hasClose = bodyLines.contains { line in
                    MarkdownBlockParser.isClosingFence(
                        line.trimmingCharacters(in: .whitespaces),
                        char: fence.char,
                        minLength: fence.length
                    )
                }
                if !hasClose {
                    activeOpenFence = (fence.char, fence.length, fence.language, afterFirst)
                    tailBlocks = [.codeBlock(id: committedBlocks.count, language: fence.language, code: afterFirst)]
                    tailIsUnambiguousPlainParagraph = false
                    return
                }
            }
        }
        let parsed = MarkdownBlockParser.parse(tailBuffer, startingBlockID: committedBlocks.count)
        tailBlocks = parsed
        let lines = tailBuffer.components(separatedBy: "\n")
        if parsed.count == 1,
           case .paragraph = parsed[0],
           !tailBuffer.contains("|"),
           lines.allSatisfy({ $0.isEmpty || MarkdownBlockParser.isUnambiguouslyPlainSingleLine($0) })
        {
            tailIsUnambiguousPlainParagraph = true
        } else {
            tailIsUnambiguousPlainParagraph = false
            // Track untrimmed raw text of the final active line ONLY if the trailing line actually
            // belongs to the parsed last block (never when trailing line is blank/indent-only like `"- foo\n  "`).
            if let lastRawLine = lines.last,
               !lastRawLine.trimmingCharacters(in: .whitespaces).isEmpty,
               let lastBlock = parsed.last
            {
                let extracted = Self.extractRawLeafMetadata(rawLine: lastRawLine, lastBlock: lastBlock)
                activeLeafRawText = extracted.rawPayload
                activeBlockquotePrefix = extracted.blockquotePrefix
                activeBlockquoteConsumedLeadingSpace = extracted.blockquoteConsumedSpace
                activeBulletMarkerChar = extracted.bulletMarker
            }
        }
    }

    private static func extractRawLeafMetadata(
        rawLine: String,
        lastBlock: MarkdownBlock
    ) -> (rawPayload: String?, blockquotePrefix: String, blockquoteConsumedSpace: Bool, bulletMarker: Character?) {
        let trimmedLeading = rawLine.drop(while: { $0 == " " || $0 == "\t" })
        switch lastBlock {
        case .heading(_, let level, _):
            let prefix = String(repeating: "#", count: level) + " "
            guard trimmedLeading.hasPrefix(prefix) else { return (nil, "", false, nil) }
            return (String(trimmedLeading.dropFirst(prefix.count)), "", false, nil)
        case .bulletList, .nestedBulletList:
            guard let marker = trimmedLeading.first,
                  trimmedLeading.hasPrefix("- ") || trimmedLeading.hasPrefix("* ") || trimmedLeading.hasPrefix("+ ")
            else {
                return (nil, "", false, nil)
            }
            return (String(trimmedLeading.dropFirst(2)), "", false, marker)
        case .orderedList, .nestedOrderedList:
            let digits = trimmedLeading.prefix { $0.isNumber }
            guard !digits.isEmpty else { return (nil, "", false, nil) }
            let afterDigits = trimmedLeading.dropFirst(digits.count)
            guard afterDigits.hasPrefix(". ") else { return (nil, "", false, nil) }
            return (String(afterDigits.dropFirst(2)), "", false, nil)
        case .blockquote(_, let fullText):
            guard trimmedLeading.hasPrefix(">") else { return (nil, "", false, nil) }
            let rest = trimmedLeading.dropFirst()
            let consumedSpace = rest.hasPrefix(" ")
            let rawPayload = consumedSpace ? String(rest.dropFirst()) : String(rest)
            let prefix: String
            if let lastNewline = fullText.lastIndex(of: "\n") {
                prefix = String(fullText[...lastNewline])
            } else {
                prefix = ""
            }
            return (rawPayload, prefix, consumedSpace, nil)
        default:
            return (nil, "", false, nil)
        }
    }
}

@Observable
@MainActor
public final class ThreadDetailViewModel {
    private nonisolated static let appStagingDirectoryName = "t3-composer-attachments"

    public let threadID: String
    public let machineID: String?
    public let client: any GoatCoreClientProtocol
    public let renderContract: ThreadFeedRenderContract
    public let biometricAuthorizer: any BiometricApprovalAuthorizer
    public let streamingTail = ThreadStreamingTailStore()
    /// Folds, groups and rows the reader opened; lives as long as this thread screen (RN `ThreadFeed.tsx:226-232`).
    public let feedState = ThreadFeedState()

    public var draftText: String = ""
    public var sendErrorMessage: String?
    public var isModelPickerPresented: Bool = false
    public var stagedAttachments: [ComposerAttachmentItem] = []
    public var inlineAskDrafts: [String: String] = [:]
    /// Drafts of the pending question cards: request id, then question id (RN parent drafts, kept while paging).
    public var pendingQuestionDrafts: [String: [String: ThreadUserInputDraftAnswer]] = [:]
    /// A failed answer or dismissal, shown as an alert over the pending cards (RN "Could not send answer").
    public var pendingRequestError: ThreadPendingRequestError?
    public var scrollState: ThreadScrollAnchorState = ThreadScrollAnchorState()

    public private(set) var isSending: Bool = false
    public private(set) var isStoppingRun: Bool = false
    public private(set) var isStagingAttachments: Bool = false
    public private(set) var inFlightOutboxIDs: Set<String> = []
    public internal(set) var inFlightDecisionIDs: Set<String> = []
    public private(set) var loadState: ThreadDetailLoadState = .idle
    public private(set) var composerConfig: ComposerConfiguration = ComposerConfiguration()
    public private(set) var outboxEntries: [OutboxMessageEntry] = []

    /// Explicit `load()` / `stopActiveRun()` generation is isolated from `silentRefreshGeneration`
    /// so confirming a send never cancels an active explicit `load()` and strands `loadState = .loading`.
    private var explicitLoadGeneration: UInt64 = 0
    private var silentRefreshGeneration: UInt64 = 0
    private var detachedCountedMessageIDs: Set<String> = []
    private var ownedStagedFileURLsByID: [String: URL] = [:]
    private var pendingOptimisticMessages: [ThreadMessageItem] = []
    private var recentlyConfirmedMessages: [ThreadMessageItem] = []
    private var activeStagingOperationCount: Int = 0
    private var pendingStagingTasks: [Task<Void, Never>] = []
    private var pendingCleanupTasks: [UUID: Task<Void, Never>] = [:]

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

    public var isDetailLoaded: Bool {
        if case .loaded = loadState { return true }
        return false
    }

    public var canSendDraft: Bool {
        isDetailLoaded
            && (!draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !stagedAttachments.isEmpty)
            && !isSending
            && !isStagingAttachments
    }

    /// Active `@mention` or `/slash` token at the end of the composer draft.
    /// `/slash` only triggers at the start of the draft with no second `/` so file paths like `/Users/jun/file`
    /// never trigger false command completions or corrupt text (Audit-N2 P2-3).
    public var activeAutocompleteToken: (trigger: ComposerAutocompleteTrigger, query: String)? {
        guard !draftText.isEmpty,
              let lastChar = draftText.last,
              !lastChar.isWhitespace else {
            return nil
        }
        guard let lastWordRange = activeTrailingWordRange() else {
            return nil
        }
        let lastWord = draftText[lastWordRange]
        if lastWord.hasPrefix("@") {
            return (.mention, String(lastWord.dropFirst()))
        }
        if lastWord.hasPrefix("/") {
            let leadingText = draftText[..<lastWordRange.lowerBound]
            let isAtDraftStart = leadingText.allSatisfy(\.isWhitespace)
            let query = String(lastWord.dropFirst())
            if isAtDraftStart && !query.contains("/") {
                return (.slash, query)
            }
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
        if let tokenRange = activeTrailingWordRange() {
            draftText.replaceSubrange(tokenRange, with: item.insertText)
        } else {
            draftText += item.insertText
        }
    }

    public func load() async {
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        loadState = .loading
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
            guard gen == explicitLoadGeneration else { return }
            applyLoadedDetail(detail)
        } catch {
            guard gen == explicitLoadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    /// Refreshes thread state in place without resetting `loadState` to `.loading` or tearing down the feed
    /// on transient errors (Audit-N2 P0-5, `RENDER-STABILITY-01`).
    public func refreshSilently() async {
        silentRefreshGeneration &+= 1
        let explicitGen = explicitLoadGeneration
        let silentGen = silentRefreshGeneration
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            applyLoadedDetail(detail)
        } catch {
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            if case .loaded = loadState {
                sendErrorMessage = "Saved, but failed to refresh thread: \(error.localizedDescription)"
            } else {
                loadState = .failed(error.localizedDescription)
            }
        }
    }

    public func sendDraft() async {
        guard !isSending, !isStagingAttachments else { return }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot send while thread is not loaded."
            return
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return
        }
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

        // Optimistic user message ensures the utterance never vanishes during network latency (Audit-N2 P1-4).
        let optimisticID = "optimistic-\(UUID().uuidString)"
        let attachmentSuffix = attachmentsSnapshot.isEmpty
            ? ""
            : "\n\nAttachments: " + attachmentsSnapshot.map(\.fileName).joined(separator: ", ")
        let optimisticMessage = ThreadMessageItem(
            id: optimisticID,
            role: .user,
            authorLabel: "You",
            body: trimmed + attachmentSuffix,
            timestampLabel: "Sending…",
            isStreaming: false
        )
        pendingOptimisticMessages.append(optimisticMessage)
        upsertMessage(optimisticMessage, countAsUnread: false)

        do {
            let appended = try await client.sendMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachmentsSnapshot,
                configuration: composerConfig
            )
            // Bump ONLY silentRefreshGeneration (never explicitLoadGeneration, so concurrent load() finishes cleanly).
            silentRefreshGeneration &+= 1
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            recordRecentlyConfirmed(appended)
            replaceOptimisticMessage(optimisticID: optimisticID, with: appended)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch GoatCoreError.environmentOffline {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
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
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
        }
    }

    public func queueCurrentDraftToOutbox() async {
        guard !isSending, !isStagingAttachments else { return }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot queue while thread is not loaded."
            return
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return
        }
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

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            let sent = try await client.retryOutboxMessage(entryID: id)
            silentRefreshGeneration &+= 1
            recordRecentlyConfirmed(sent)
            outboxEntries.removeAll { $0.id == id }
            upsertMessage(sent, countAsUnread: false)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func cancelOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            try await client.cancelOutboxMessage(entryID: id)
            outboxEntries.removeAll { $0.id == id }
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func stopActiveRun() async {
        guard !isStoppingRun else { return }
        isStoppingRun = true
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        defer { isStoppingRun = false }
        do {
            let detail = try await client.stopThreadRun(threadID: threadID)
            guard gen == explicitLoadGeneration else { return }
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

    /// Production file-picker entry point called by `ThreadComposerComponents.fileImporter`.
    /// Immediately marks `isStagingAttachments = true` (gating sends) and dispatches zero-copy
    /// `FileManager.copyItem` work completely off `@MainActor` (C-Gate P1).
    public func stageImportedFileURLs(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        sendErrorMessage = nil
        beginStagingOperation()
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let task = Task { @MainActor [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Self.copyScopedAttachmentsToStaging(inputs: scopedInputs, stagingDirectory: nil)
            }.value
            guard let self else {
                // ViewModel deallocated mid-copy: immediately clean up orphaned staged copies (C-Gate R3 P2).
                let orphaned = Array(result.ownedURLsByID.values)
                if !orphaned.isEmpty {
                    Task.detached(priority: .utility) {
                        let fm = FileManager.default
                        for url in orphaned {
                            try? fm.removeItem(at: url)
                        }
                    }
                }
                return
            }
            self.applyStagingResult(result)
            self.endStagingOperation()
        }
        pendingStagingTasks.append(task)
    }

    /// Synchronous test-compatible overload accepting an explicit `stagingDirectory` while still using
    /// zero-copy `FileManager.copyItem` (avoiding `Data(contentsOf:)` full-file RAM spikes).
    public func stageImportedFileURLs(_ urls: [URL], stagingDirectory: URL) {
        sendErrorMessage = nil
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let result = Self.copyScopedAttachmentsToStaging(inputs: scopedInputs, stagingDirectory: stagingDirectory)
        applyStagingResult(result)
    }

    /// Async entry point performing attachment file validation and zero-copy staging completely off `@MainActor`.
    public func stageImportedFileURLsAsync(_ urls: [URL], stagingDirectory: URL? = nil) async {
        guard !urls.isEmpty else { return }
        sendErrorMessage = nil
        beginStagingOperation()
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let result = await Task.detached(priority: .userInitiated) {
            Self.copyScopedAttachmentsToStaging(inputs: scopedInputs, stagingDirectory: stagingDirectory)
        }.value
        applyStagingResult(result)
        endStagingOperation()
    }

    /// Awaits all background attachment staging operations started via `stageImportedFileURLs(_:)`.
    public func waitForPendingAttachmentStaging() async {
        while !pendingStagingTasks.isEmpty {
            let tasks = pendingStagingTasks
            pendingStagingTasks.removeAll()
            for task in tasks {
                await task.value
            }
        }
    }

    /// Deterministically awaits all background staged-file unlink tasks.
    public func waitForPendingAttachmentCleanup() async {
        while !pendingCleanupTasks.isEmpty {
            let tasks = Array(pendingCleanupTasks.values)
            for task in tasks {
                await task.value
            }
            await Task.yield()
        }
    }

    private struct ScopedAttachmentURL: Sendable {
        let url: URL
        let didStartScope: Bool
    }

    private struct AttachmentStagingBatchResult: Sendable {
        let items: [ComposerAttachmentItem]
        let ownedURLsByID: [String: URL]
        let lastError: String?
    }

    private func beginStagingOperation() {
        activeStagingOperationCount += 1
        isStagingAttachments = true
    }

    private func endStagingOperation() {
        activeStagingOperationCount = max(0, activeStagingOperationCount - 1)
        isStagingAttachments = activeStagingOperationCount > 0
    }

    private func applyStagingResult(_ result: AttachmentStagingBatchResult) {
        if let err = result.lastError {
            sendErrorMessage = err
        }
        for (id, url) in result.ownedURLsByID {
            ownedStagedFileURLsByID[id] = url
        }
        for item in result.items {
            addStagedAttachment(item)
        }
    }

    private nonisolated static func copyScopedAttachmentsToStaging(
        inputs: [ScopedAttachmentURL],
        stagingDirectory: URL?
    ) -> AttachmentStagingBatchResult {
        defer {
            for input in inputs where input.didStartScope {
                input.url.stopAccessingSecurityScopedResource()
            }
        }
        let fileManager = FileManager.default
        let targetDir: URL
        if let stagingDirectory {
            targetDir = stagingDirectory
        } else {
            let base = fileManager.urls(for: .cachesDirectory, in: .userDomainMask).first
                ?? fileManager.temporaryDirectory
            targetDir = base.appendingPathComponent(appStagingDirectoryName, isDirectory: true)
        }

        do {
            try fileManager.createDirectory(at: targetDir, withIntermediateDirectories: true)
        } catch {
            return AttachmentStagingBatchResult(
                items: [],
                ownedURLsByID: [:],
                lastError: "Could not prepare attachment staging folder: \(error.localizedDescription)"
            )
        }

        var stagedItems: [ComposerAttachmentItem] = []
        var ownedURLs: [String: URL] = [:]
        var lastError: String?

        for input in inputs {
            let url = input.url
            guard url.isFileURL else {
                lastError = "Only local files can be attached."
                continue
            }
            guard fileManager.fileExists(atPath: url.path),
                  fileManager.isReadableFile(atPath: url.path) else {
                lastError = "Selected file '\(url.lastPathComponent)' could not be read."
                continue
            }
            let values: URLResourceValues
            do {
                values = try url.resourceValues(forKeys: [.isRegularFileKey, .contentTypeKey, .fileSizeKey])
            } catch {
                lastError = "Could not inspect '\(url.lastPathComponent)': \(error.localizedDescription)"
                continue
            }
            guard values.isRegularFile == true else {
                lastError = "Folders cannot be attached directly."
                continue
            }

            let sanitizedName = url.lastPathComponent.replacingOccurrences(of: "/", with: "_")
            let stagedURL = targetDir.appendingPathComponent("\(UUID().uuidString.prefix(8))-\(sanitizedName)")
            do {
                try fileManager.copyItem(at: url, to: stagedURL)
                let byteCount: Int64
                if let size = values.fileSize {
                    byteCount = Int64(size)
                } else if let attrs = try? fileManager.attributesOfItem(atPath: stagedURL.path),
                          let num = attrs[.size] as? NSNumber {
                    byteCount = num.int64Value
                } else {
                    byteCount = 0
                }
                let mimeType = values.contentType?.preferredMIMEType ?? "application/octet-stream"
                let itemID = "att-\(stagedURL.lastPathComponent)"
                let item = ComposerAttachmentItem(
                    id: itemID,
                    fileName: sanitizedName,
                    mimeType: mimeType,
                    sizeLabel: StorageCacheBreakdown.formatBytes(byteCount),
                    localURI: stagedURL.absoluteString
                )
                stagedItems.append(item)
                ownedURLs[itemID] = stagedURL
            } catch {
                lastError = "Could not copy '\(sanitizedName)' into staging: \(error.localizedDescription)"
            }
        }

        return AttachmentStagingBatchResult(
            items: stagedItems,
            ownedURLsByID: ownedURLs,
            lastError: lastError
        )
    }

    /// Canonical app-owned staging root (`Caches/t3-composer-attachments`).
    internal nonisolated static func defaultAppStagingRootURL() -> URL {
        let fileManager = FileManager.default
        let base = fileManager.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? fileManager.temporaryDirectory
        return base.appendingPathComponent(appStagingDirectoryName, isDirectory: true)
            .resolvingSymlinksInPath()
            .standardizedFileURL
    }

    /// Strict ownership check for persisted outbox cleanup: ONLY direct regular non-symlink files
    /// residing immediately inside the exact canonical `defaultAppStagingRootURL()` qualify.
    /// Rejects arbitrary paths outside the real staging root (even if they contain a folder named
    /// `t3-composer-attachments`), symlinks, and directories (C-Gate R3 P1).
    private nonisolated static func isDirectRegularFileInExactAppStagingRoot(_ url: URL) -> Bool {
        guard url.isFileURL else { return false }
        let appRoot = defaultAppStagingRootURL()
        let standardized = url.standardizedFileURL
        guard standardized.deletingLastPathComponent().resolvingSymlinksInPath().standardizedFileURL.path == appRoot.path else {
            return false
        }
        guard let values = try? standardized.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              values.isRegularFile == true,
              values.isSymbolicLink != true
        else {
            return false
        }
        let resolvedTarget = standardized.resolvingSymlinksInPath().standardizedFileURL
        return resolvedTarget.deletingLastPathComponent().path == appRoot.path
    }

    /// Deletes app-owned staged attachment copies (explicitly tracked in `ownedStagedFileURLsByID` OR
    /// verified as direct regular non-symlink files inside the exact canonical app staging root).
    private func deleteOwnedStagedFiles(for attachments: [ComposerAttachmentItem]) {
        var urlsToDelete: [URL] = []
        var seenPaths: Set<String> = []
        for attachment in attachments {
            if let ownedURL = ownedStagedFileURLsByID.removeValue(forKey: attachment.id) {
                let path = ownedURL.standardizedFileURL.path
                if seenPaths.insert(path).inserted {
                    urlsToDelete.append(ownedURL)
                }
            } else if let uri = URL(string: attachment.localURI),
                      Self.isDirectRegularFileInExactAppStagingRoot(uri)
            {
                let path = uri.standardizedFileURL.path
                if seenPaths.insert(path).inserted {
                    urlsToDelete.append(uri)
                }
            }
        }
        enqueueBackgroundUnlink(urlsToDelete)
    }

    private func enqueueBackgroundUnlink(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        let token = UUID()
        let task = Task.detached(priority: .utility) {
            let fm = FileManager.default
            for url in urls {
                try? fm.removeItem(at: url)
            }
        }
        pendingCleanupTasks[token] = task
        Task { @MainActor [weak self] in
            await task.value
            self?.pendingCleanupTasks.removeValue(forKey: token)
        }
    }

    public func removeStagedAttachment(id: String) {
        let matching = stagedAttachments.filter { $0.id == id }
        stagedAttachments.removeAll { $0.id == id }
        if !matching.isEmpty {
            deleteOwnedStagedFiles(for: matching)
        } else if let ownedURL = ownedStagedFileURLsByID.removeValue(forKey: id) {
            enqueueBackgroundUnlink([ownedURL])
        }
    }

    public func resolveInlineApproval(decisionID: String, action: InboxDecisionAction) async {
        guard !isDecisionBusy(decisionID) else { return }
        sendErrorMessage = nil
        // Fail closed if approval metadata is missing or already resolved.
        guard let matchingApproval = messages.compactMap(\.inlineApproval).first(where: { $0.decisionID == decisionID }),
              matchingApproval.resolutionLabel == nil else {
            sendErrorMessage = "Cannot resolve unknown or already-resolved approval \(decisionID)."
            return
        }

        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(decisionID)
        ThreadDecisionInFlightBridge.shared.begin(decisionID, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(decisionID)
            ThreadDecisionInFlightBridge.shared.end(decisionID, scopeKey: scopeKey)
        }

        // No biometric prompt here: RN's pending approval card sends the decision directly
        // (use-selected-thread-requests.ts:335-362); RN uses biometrics only in the QR approval sheet.
        do {
            try await client.resolveDecision(decisionID: decisionID, action: action)
            ThreadDecisionInFlightBridge.shared.markAwaitingResolution(decisionID, scopeKey: scopeKey)
            patchInlineApprovalResolution(
                decisionID: decisionID,
                label: action.resolutionLabel
            )
            await refreshSilently()
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func answerInlineAsk(decisionID: String, answer: String) async {
        guard !isDecisionBusy(decisionID) else { return }
        let trimmed = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        sendErrorMessage = nil

        // Fail closed if ask metadata is missing or already answered.
        guard let matchingAsk = messages.compactMap(\.askRequest).first(where: { $0.decisionID == decisionID }),
              matchingAsk.answeredText == nil else {
            sendErrorMessage = "Cannot answer unknown or already-answered question \(decisionID)."
            return
        }

        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(decisionID)
        ThreadDecisionInFlightBridge.shared.begin(decisionID, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(decisionID)
            ThreadDecisionInFlightBridge.shared.end(decisionID, scopeKey: scopeKey)
        }

        do {
            try await client.answerDecision(decisionID: decisionID, answer: trimmed)
            inlineAskDrafts.removeValue(forKey: decisionID)
            patchInlineAskAnswer(decisionID: decisionID, answer: trimmed)
            await refreshSilently()
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    // MARK: - Leaf Streaming & Scroll Anchor Control

    public func appendStreamingChunk(_ chunk: String, for messageID: String) {
        if let previousID = streamingTail.messageID, previousID != messageID {
            commitStreamingMessageToLoadedState(
                messageID: previousID,
                text: streamingTail.text,
                clearAllStreamingFlags: false
            )
        }

        if streamingTail.messageID != messageID {
            let existingBody = ensureStreamingRowExists(messageID: messageID)
            streamingTail.reset(messageID: messageID, initialText: existingBody + chunk)
        } else {
            streamingTail.appendChunk(chunk)
        }

        // Increment detached unread count at most ONCE per message (never per token chunk).
        if !scrollState.isPinnedToBottom, detachedCountedMessageIDs.insert(messageID).inserted {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    public func finalizeStreamingTail() {
        let activeID = streamingTail.messageID
        let tailText = streamingTail.text

        commitStreamingMessageToLoadedState(
            messageID: activeID,
            text: tailText,
            clearAllStreamingFlags: true
        )
        streamingTail.reset(messageID: nil, initialText: "")
    }

    public func updateScrollPinnedToBottom(_ isPinned: Bool) {
        scrollState.isPinnedToBottom = isPinned
        if isPinned {
            scrollState.unreadWhileDetachedCount = 0
            detachedCountedMessageIDs.removeAll()
        }
    }

    public func updateScrollDragging(_ isDragging: Bool) {
        scrollState.isUserDragging = isDragging
    }

    public func markJumpedToBottom() {
        scrollState.isPinnedToBottom = true
        scrollState.unreadWhileDetachedCount = 0
        detachedCountedMessageIDs.removeAll()
    }

    // MARK: - Internal State Helpers

    private func recordRecentlyConfirmed(_ message: ThreadMessageItem) {
        recentlyConfirmedMessages.removeAll { $0.id == message.id }
        recentlyConfirmedMessages.append(message)
        if recentlyConfirmedMessages.count > 16 {
            recentlyConfirmedMessages.removeFirst(recentlyConfirmedMessages.count - 16)
        }
    }

    private func ensureStreamingRowExists(messageID: String) -> String {
        guard case .loaded(let existing) = loadState else { return "" }
        if let idx = existing.messages.firstIndex(where: { $0.id == messageID }) {
            let msg = existing.messages[idx]
            if !msg.isStreaming || !existing.isStreamingActive {
                var nextMessages = existing.messages
                nextMessages[idx] = ThreadMessageItem(
                    id: msg.id,
                    role: msg.role,
                    authorLabel: msg.authorLabel,
                    body: msg.body,
                    timestampLabel: msg.timestampLabel,
                    isStreaming: true,
                    toolCalls: msg.toolCalls,
                    diffPreview: msg.diffPreview,
                    inlineApproval: msg.inlineApproval,
                    askRequest: msg.askRequest
                )
                loadState = .loaded(
                    ThreadDetailSnapshot(
                        summary: existing.summary,
                        messages: nextMessages,
                        activeModelLabel: existing.activeModelLabel,
                        composerConfig: composerConfig,
                        availableModels: existing.availableModels,
                        autocompleteItems: existing.autocompleteItems,
                        outboxEntries: outboxEntries,
                        isStreamingActive: true,
                        isMachineOffline: existing.isMachineOffline,
                        feed: existing.feed
                    )
                )
            }
            return msg.body
        }

        let newRow = ThreadMessageItem(
            id: messageID,
            role: .assistant,
            authorLabel: "Assistant",
            body: "",
            timestampLabel: "Now",
            isStreaming: true
        )
        loadState = .loaded(
            ThreadDetailSnapshot(
                summary: existing.summary,
                messages: existing.messages + [newRow],
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                availableModels: existing.availableModels,
                autocompleteItems: existing.autocompleteItems,
                outboxEntries: outboxEntries,
                isStreamingActive: true,
                isMachineOffline: existing.isMachineOffline,
                feed: existing.feed
            )
        )
        return ""
    }

    private func commitStreamingMessageToLoadedState(
        messageID: String?,
        text: String,
        clearAllStreamingFlags: Bool
    ) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            if let messageID, msg.id == messageID {
                let finalBody = text.isEmpty ? msg.body : text
                return ThreadMessageItem(
                    id: msg.id,
                    role: msg.role,
                    authorLabel: msg.authorLabel,
                    body: finalBody,
                    timestampLabel: msg.timestampLabel,
                    isStreaming: false,
                    toolCalls: msg.toolCalls,
                    diffPreview: msg.diffPreview,
                    inlineApproval: msg.inlineApproval,
                    askRequest: msg.askRequest
                )
            }
            if clearAllStreamingFlags && msg.isStreaming {
                return ThreadMessageItem(
                    id: msg.id,
                    role: msg.role,
                    authorLabel: msg.authorLabel,
                    body: msg.body,
                    timestampLabel: msg.timestampLabel,
                    isStreaming: false,
                    toolCalls: msg.toolCalls,
                    diffPreview: msg.diffPreview,
                    inlineApproval: msg.inlineApproval,
                    askRequest: msg.askRequest
                )
            }
            return msg
        }
        // Prime shared block cache with canonical parse once at turn completion (zero stale-block poisoning).
        if !text.isEmpty {
            let canonicalBlocks = MarkdownBlockParser.parse(text)
            MarkdownBlockParser.primeCache(source: text, blocks: canonicalBlocks)
        }
        let stillStreaming = clearAllStreamingFlags
            ? false
            : updatedMessages.contains(where: \.isStreaming)
        loadState = .loaded(
            ThreadDetailSnapshot(
                summary: existing.summary,
                messages: updatedMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                availableModels: existing.availableModels,
                autocompleteItems: existing.autocompleteItems,
                outboxEntries: outboxEntries,
                isStreamingActive: stillStreaming,
                isMachineOffline: existing.isMachineOffline,
                feed: existing.feed
            )
        )
    }

    private func activeTrailingWordRange() -> Range<String.Index>? {
        guard !draftText.isEmpty else { return nil }
        var start = draftText.endIndex
        while start > draftText.startIndex {
            let prev = draftText.index(before: start)
            if draftText[prev].isWhitespace {
                break
            }
            start = prev
        }
        return start < draftText.endIndex ? start..<draftText.endIndex : nil
    }

    private func applyLoadedDetail(_ detail: ThreadDetailSnapshot) {
        var merged = Self.deduplicatedMessages(detail.messages)
        // Drop confirmed entries that the server snapshot now contains; retain any not yet visible in a stale load.
        let serverIDs = Set(merged.map(\.id))
        recentlyConfirmedMessages.removeAll { serverIDs.contains($0.id) }
        for confirmed in recentlyConfirmedMessages where !merged.contains(where: { $0.id == confirmed.id }) {
            merged.append(confirmed)
        }
        for pending in pendingOptimisticMessages where !merged.contains(where: { $0.id == pending.id }) {
            merged.append(pending)
        }
        let normalizedDetail = ThreadDetailSnapshot(
            summary: detail.summary,
            messages: merged,
            activeModelLabel: detail.activeModelLabel,
            composerConfig: detail.composerConfig,
            availableModels: detail.availableModels,
            autocompleteItems: detail.autocompleteItems,
            outboxEntries: detail.outboxEntries,
            isStreamingActive: detail.isStreamingActive,
            isMachineOffline: detail.isMachineOffline,
            feed: detail.feed
        )
        loadState = .loaded(normalizedDetail)
        releaseResolvedDecisions()
        composerConfig = detail.composerConfig
        outboxEntries = detail.outboxEntries
        if let streaming = merged.last(where: \.isStreaming) {
            if streamingTail.messageID != streaming.id || streamingTail.text.count < streaming.body.count {
                streamingTail.reset(messageID: streaming.id, initialText: streaming.body)
            }
        } else {
            streamingTail.reset(messageID: nil, initialText: "")
        }
    }

    private func upsertMessage(_ message: ThreadMessageItem, countAsUnread: Bool = true) {
        guard case .loaded(let existing) = loadState else { return }
        var nextMessages = existing.messages
        if let existingIdx = nextMessages.firstIndex(where: { $0.id == message.id }) {
            nextMessages[existingIdx] = message
        } else {
            nextMessages.append(message)
        }
        let updated = ThreadDetailSnapshot(
            summary: existing.summary,
            messages: nextMessages,
            activeModelLabel: composerConfig.modelLabel,
            composerConfig: composerConfig,
            availableModels: existing.availableModels,
            autocompleteItems: existing.autocompleteItems,
            outboxEntries: outboxEntries,
            isStreamingActive: existing.isStreamingActive,
            isMachineOffline: existing.isMachineOffline,
            feed: existing.feed
        )
        loadState = .loaded(updated)
        if countAsUnread, !scrollState.isPinnedToBottom, detachedCountedMessageIDs.insert(message.id).inserted {
            scrollState.unreadWhileDetachedCount += 1
        }
    }

    private func replaceOptimisticMessage(optimisticID: String, with confirmed: ThreadMessageItem) {
        guard case .loaded(let existing) = loadState else { return }
        var nextMessages = existing.messages
        nextMessages.removeAll { $0.id == confirmed.id && $0.id != optimisticID }
        if let idx = nextMessages.firstIndex(where: { $0.id == optimisticID }) {
            nextMessages[idx] = confirmed
        } else {
            nextMessages.append(confirmed)
        }
        if detachedCountedMessageIDs.remove(optimisticID) != nil {
            detachedCountedMessageIDs.insert(confirmed.id)
        }
        loadState = .loaded(
            ThreadDetailSnapshot(
                summary: existing.summary,
                messages: nextMessages,
                activeModelLabel: composerConfig.modelLabel,
                composerConfig: composerConfig,
                availableModels: existing.availableModels,
                autocompleteItems: existing.autocompleteItems,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                isMachineOffline: existing.isMachineOffline,
                feed: existing.feed
            )
        )
    }

    private func removeMessage(id: String) {
        if detachedCountedMessageIDs.remove(id) != nil {
            scrollState.unreadWhileDetachedCount = max(0, scrollState.unreadWhileDetachedCount - 1)
        }
        guard case .loaded(let existing) = loadState else { return }
        let nextMessages = existing.messages.filter { $0.id != id }
        loadState = .loaded(
            ThreadDetailSnapshot(
                summary: existing.summary,
                messages: nextMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                availableModels: existing.availableModels,
                autocompleteItems: existing.autocompleteItems,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                isMachineOffline: existing.isMachineOffline,
                feed: existing.feed
            )
        )
    }

    private func patchInlineApprovalResolution(decisionID: String, label: String) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let approval = msg.inlineApproval, approval.decisionID == decisionID else { return msg }
            return ThreadMessageItem(
                id: msg.id,
                role: msg.role,
                authorLabel: msg.authorLabel,
                body: msg.body,
                timestampLabel: msg.timestampLabel,
                isStreaming: msg.isStreaming,
                toolCalls: msg.toolCalls,
                diffPreview: msg.diffPreview,
                inlineApproval: ThreadInlineApprovalCard(
                    decisionID: approval.decisionID,
                    title: approval.title,
                    summary: approval.summary,
                    requiresBiometricApproval: approval.requiresBiometricApproval,
                    resolutionLabel: label,
                    options: approval.options,
                    canRespond: approval.canRespond
                ),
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
                isStreamingActive: existing.isStreamingActive,
                isMachineOffline: existing.isMachineOffline,
                feed: existing.feed
            )
        )
    }

    func patchInlineAskAnswer(decisionID: String, answer: String) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let ask = msg.askRequest, ask.decisionID == decisionID else { return msg }
            return ThreadMessageItem(
                id: msg.id,
                role: msg.role,
                authorLabel: msg.authorLabel,
                body: msg.body,
                timestampLabel: msg.timestampLabel,
                isStreaming: msg.isStreaming,
                toolCalls: msg.toolCalls,
                diffPreview: msg.diffPreview,
                inlineApproval: msg.inlineApproval,
                askRequest: ask.answered(answer)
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
                isStreamingActive: existing.isStreamingActive,
                isMachineOffline: existing.isMachineOffline,
                feed: existing.feed
            )
        )
    }

    private static func deduplicatedMessages(_ items: [ThreadMessageItem]) -> [ThreadMessageItem] {
        var indexByID: [String: Int] = [:]
        var result: [ThreadMessageItem] = []
        result.reserveCapacity(items.count)
        for item in items {
            if let existingIndex = indexByID[item.id] {
                result[existingIndex] = item
            } else {
                indexByID[item.id] = result.count
                result.append(item)
            }
        }
        return result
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
