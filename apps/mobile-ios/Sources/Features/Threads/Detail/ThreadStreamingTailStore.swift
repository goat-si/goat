import Foundation
import Observation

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
    @ObservationIgnored private let useRustStreamingBridge: Bool
    @ObservationIgnored private let rustStreamingBridge: RustStreamingMarkdownBridge?
    @ObservationIgnored private var pendingRustChunks: [String] = []
    @ObservationIgnored private var needsRustReset: Bool = false
    @ObservationIgnored private var rustSessionHasContent: Bool = false
    @ObservationIgnored private var cachedRustDocument: RustRichMarkdownParsedDocument?

    /// Enables Rust incremental `StreamingMarkdownSession` (`RustStreamingMarkdownBridge`) in live iOS builds
    /// while keeping pure-Swift unit test runs on macOS deterministic unless explicitly opted in.
    public nonisolated static var defaultUseRustStreamingBridge: Bool {
        #if canImport(GoatClientCore)
        return true
        #else
        return false
        #endif
    }

    /// The streamed text ends inside a fence that has not closed (RN keeps diagrams as code until `isComplete`).
    /// Committed blocks end on block boundaries, so only the uncommitted tail can hold an open fence.
    public var isInsideOpenFence: Bool {
        activeOpenFence != nil || ThreadRichFenceRoute.endsInsideOpenFence(tailBuffer)
    }

    public init(useRustStreamingBridge: Bool = ThreadStreamingTailStore.defaultUseRustStreamingBridge) {
        self.useRustStreamingBridge = useRustStreamingBridge
        self.rustStreamingBridge = useRustStreamingBridge ? RustStreamingMarkdownBridge() : nil
    }

    /// Incrementally parsed rich Markdown AST from `RustStreamingMarkdownBridge` (`LANE-RS-7`),
    /// coalescing burst token chunks so FFI runs at most once per demand read.
    public var renderedDocument: RustRichMarkdownParsedDocument? {
        guard useRustStreamingBridge, let bridge = rustStreamingBridge else { return nil }
        guard !text.isEmpty else {
            cachedRustDocument = nil
            return nil
        }
        if text != syncedText {
            rebuildIncrementalState(from: text)
        }
        if needsRustReset {
            needsRustReset = false
            pendingRustChunks.removeAll(keepingCapacity: true)
            rustSessionHasContent = true
            cachedRustDocument = bridge.reset(fullText: text, preserveSoftBreaks: true)
        } else if !pendingRustChunks.isEmpty {
            let joined = pendingRustChunks.joined()
            pendingRustChunks.removeAll(keepingCapacity: true)
            rustSessionHasContent = true
            cachedRustDocument = bridge.appendDelta(chunk: joined, preserveSoftBreaks: true)
        } else if cachedRustDocument == nil {
            rustSessionHasContent = true
            cachedRustDocument = bridge.reset(fullText: text, preserveSoftBreaks: true)
        }
        return cachedRustDocument
    }

    /// Finalizes the active Rust incremental streaming session when the turn finishes using a single
    /// buffered flush + `finish()` pass, priming `RustRichMarkdownBridge`'s document cache so the
    /// settled message view renders with an immediate cache hit and zero O(N^2) per-frame FFI reparses.
    @discardableResult
    public func finish() -> RustRichMarkdownParsedDocument? {
        guard useRustStreamingBridge, let bridge = rustStreamingBridge, !text.isEmpty else {
            return nil
        }
        if text != syncedText {
            rebuildIncrementalState(from: text)
        }
        if needsRustReset {
            needsRustReset = false
            pendingRustChunks.removeAll(keepingCapacity: true)
            bridge.resetBuffered(fullText: text)
            rustSessionHasContent = true
        } else if !pendingRustChunks.isEmpty {
            let joined = pendingRustChunks.joined()
            pendingRustChunks.removeAll(keepingCapacity: true)
            bridge.appendDeltaBuffered(chunk: joined)
            rustSessionHasContent = true
        } else if !rustSessionHasContent {
            bridge.resetBuffered(fullText: text)
            rustSessionHasContent = true
        }
        let finalized = bridge.finish(preserveSoftBreaks: true)
        cachedRustDocument = finalized
        return finalized
    }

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
        // Short-circuit idle empty resets so non-streaming snapshot refreshes incur zero FFI work.
        if messageID == nil,
           initialText.isEmpty,
           self.messageID == nil,
           self.text.isEmpty,
           !rustSessionHasContent,
           !needsRustReset,
           pendingRustChunks.isEmpty,
           cachedRustDocument == nil
        {
            return
        }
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
        if useRustStreamingBridge, !needsRustReset {
            pendingRustChunks.append(chunk)
        }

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
        if useRustStreamingBridge {
            pendingRustChunks.removeAll(keepingCapacity: false)
            cachedRustDocument = nil
            if fullText.isEmpty {
                needsRustReset = false
                if rustSessionHasContent {
                    rustStreamingBridge?.resetBuffered(fullText: "")
                    rustSessionHasContent = false
                }
            } else {
                needsRustReset = true
            }
        }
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
            // The cached open state bypasses the streaming scan, so both callers must accept the opener.
            if let fence = MarkdownBlockParser.parseOpeningFence(firstLine),
               ThreadRichFenceRoute.streamingFence(firstLine) != nil {
                let afterFirst = String(tailBuffer[tailBuffer.index(after: firstNewline)...])
                let bodyLines = afterFirst.components(separatedBy: "\n")
                let hasClose = bodyLines.contains { line in
                    guard let closer = ThreadRichFenceRoute.streamingFence(line) else { return false }
                    return closer.marker == fence.char && closer.length >= fence.length
                        && closer.info.unicodeScalars.allSatisfy(isJSWhitespace)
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
            if rawPayload.allSatisfy(\.isWhitespace), !fullText.isEmpty {
                // The parsed quote ends before a line with nothing but its marker.
                prefix = fullText + "\n"
            } else if let lastNewline = fullText.lastIndex(of: "\n") {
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
