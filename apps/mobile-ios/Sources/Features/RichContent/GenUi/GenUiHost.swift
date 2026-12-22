import SwiftUI

/// What the screen around a GenUI card can do for it (RN GenUiCardHost.tsx:8-17). A nil action renders the controls
/// that need it disabled, never dead (GenUiCardHost.tsx:73-86). Thread replies pass only openFile, as RN wires only
/// onOpenFile there (AssistantMarkdownBlocks.tsx:260); the GOAT Bot chat passes all three; artifacts pass none.
public struct GenUiHostActions: Sendable {
    public var followUp: (@MainActor @Sendable (String) -> Void)?
    public var composerPrefill: (@MainActor @Sendable (String) -> Void)?
    public var openFile: (@MainActor @Sendable (String, Int?) -> Void)?
    public var canOperateHost: Bool

    public init(followUp: (@MainActor @Sendable (String) -> Void)? = nil,
                composerPrefill: (@MainActor @Sendable (String) -> Void)? = nil,
                openFile: (@MainActor @Sendable (String, Int?) -> Void)? = nil,
                canOperateHost: Bool = true) {
        self.followUp = followUp
        self.composerPrefill = composerPrefill
        self.openFile = openFile
        self.canOperateHost = canOperateHost
    }

    /// RN canHandleIntentKind: card-local kinds always, host kinds only with their action.
    func canHandle(_ intent: GenUiIntent) -> Bool {
        switch intent {
        case .sendPrompt, .submitForm: return canOperateHost && followUp != nil
        case .runCommandProposal: return canOperateHost && composerPrefill != nil
        case .openFile: return canOperateHost && openFile != nil
        case .setState, .resetState, .copyText, .dismiss: return true
        }
    }

    /// RN handleIntent for the host kinds; true when the screen carried it out.
    @MainActor
    func perform(_ intent: GenUiResolvedIntent) -> Bool {
        switch intent {
        case .sendPrompt(let text):
            guard canOperateHost, let followUp, !GenUiValidator.jsTrimmed(text).isEmpty else { return false }
            followUp(text)
            return true
        case .submitForm(_, _, let summaryText):
            guard canOperateHost, let followUp, !GenUiValidator.jsTrimmed(summaryText).isEmpty else { return false }
            followUp(summaryText)
            return true
        case .runCommandProposal(let command, _):
            // A draft only: the composer is filled, nothing is sent or run (GenUiCardHost.tsx:44-49).
            guard canOperateHost, let composerPrefill, !GenUiValidator.jsTrimmed(command).isEmpty else { return false }
            composerPrefill(command)
            return true
        case .openFile(let relativePath, let line):
            // Checked again here, as RN does before navigating (GenUiCardHost.tsx:20-26,53-60).
            guard canOperateHost, let openFile, let path = Self.workspaceRelativePath(relativePath) else { return false }
            openFile(path, line)
            return true
        case .copyText, .setState, .resetState, .dismiss:
            return true
        }
    }

    /// The card's workspace-relative path, or nil when it is absolute, escapes the workspace or names a scheme.
    static func workspaceRelativePath(_ path: String) -> String? {
        try? GenUiValidator.relativePath(path)
    }
}

private struct GenUiHostKey: EnvironmentKey {
    static let defaultValue: GenUiHostActions? = nil
}

public extension EnvironmentValues {
    /// Set on assistant replies, sent messages and markdown artifacts: their genui and interactive-card fences render as
    /// cards. Unset (user bubbles, workspace files) they stay code blocks (RN UserMessageContent.tsx:167,198;
    /// FileMarkdownPreview.tsx:248).
    var genUiHost: GenUiHostActions? {
        get { self[GenUiHostKey.self] }
        set { self[GenUiHostKey.self] = newValue }
    }
}

/// RN GenUiCardCopy (types.ts:3-13), from the localized catalog (GenUiCardHost.tsx:87-97).
struct GenUiCardCopy: Equatable {
    var streamingLabel = GoatL10n.string(.genuiPreparing)
    var dismissedLabel = GoatL10n.string(.genuiDismissed)
    var restoreLabel = GoatL10n.string(.genuiRestore)
    var dismissLabel = GoatL10n.string(.genuiDismiss)
    var copiedLabel = GoatL10n.string(.genuiCopied)
    var copyLabel = GoatL10n.string(.genuiCopy)
    var resetLabel = GoatL10n.string(.genuiReset)
    var expandLabel = GoatL10n.string(.genuiShow)
    var collapseLabel = GoatL10n.string(.genuiHide)
}

/// Which fenced blocks of one message render as GenUI cards: RN splitAssistantMarkdownBlocks
/// (assistantMarkdownGenUi.ts:21-66) with splitLiveVisualBlocks' budget (liveVisualBlocks.ts:216-227), over the blocks
/// the native renderer draws. One budget of 8 cards and 256 KiB is spent in document order; a card over it stays a code
/// block. A fold gets what the blocks before it left and is charged for its own cards, counted by this same plan of its
/// body, so counting and drawing agree. A fold nested deeper than 8 keeps what is left, and nothing after it counts.
struct GenUiBlockPlan: Equatable {
    struct Card: Equatable {
        let language: String
        let title: String?
        let isFinal: Bool
    }

    static let maxFoldDepth = 8

    /// Every card of the message: a top-level card by its block's id, and a card inside a fold by a negative number of
    /// its own, since a fold's blocks are numbered from the start again. The fold's renderer plans its body itself.
    private(set) var cards: [Int: Card] = [:]
    /// What is left for each fold, by its block's id.
    private(set) var foldBudgets: [Int: GenUiBudget] = [:]
    private(set) var remaining: GenUiBudget

    /// Whether any fence could open a card, so messages without one skip the plan (and its <details> scan) on every
    /// streamed token.
    static func mayHoldCards(_ blocks: [MarkdownBlock], foldBlocks: [Int: [MarkdownBlock]] = [:]) -> Bool {
        blocks.contains { block in
            switch block {
            case .codeBlock(_, let info, _):
                return cardLanguage(info: info) != nil
            case .details(let id, _, let body, _):
                // Parsed folds hold their body as blocks. Only the plan bounds their depth, so any such fold is planned.
                return foldBlocks[id] != nil || mayHoldCards(foldBody: body)
            default:
                return false
            }
        }
    }

    private static func mayHoldCards(foldBody: String) -> Bool {
        ["genui", "interactive-card"].contains { foldBody.range(of: $0, options: .caseInsensitive) != nil }
    }

    /// The fence's language when it opens a card: the info string's first word (JavaScript whitespace), ASCII-lowercased.
    static func cardLanguage(info: String?) -> (language: String, meta: String)? {
        guard let info else { return nil }
        let scalars = GenUiValidator.jsTrimmed(info).unicodeScalars
        let space = scalars.firstIndex(where: GenUiValidator.isJavaScriptWhitespace)
        let language = GenUiValidator.asciiLowercased(String(String.UnicodeScalarView(space.map { scalars[..<$0] } ?? scalars[...])))
        guard language == "genui" || language == "interactive-card" else { return nil }
        let meta = space.map { String(String.UnicodeScalarView(scalars[scalars.index(after: $0)...])) } ?? ""
        return (language, meta)
    }

    /// Only block-level details tags can open a fold. Ignore inline examples,
    /// quoted attributes and comments. Consume each line once even on incomplete tags.
    static func foldTags(in text: String) -> [Int] {
        guard text.utf8.contains(60) else { return [] }
        let bytes = GenUiValidator.asciiLowercasedBytes(text)
        let open = Array("<details".utf8), close = Array("</details".utf8)
        var tags: [Int] = []
        var inComment = false
        for line in bytes.split(separator: 10) {
            var i = line.startIndex
            var blockStart = true
            var ticks = 0
            while i < line.endIndex {
                let byte = line[i]
                if inComment {
                    if byte == 45, line[i...].starts(with: "-->".utf8) {
                        inComment = false
                        i += 3
                    } else { i += 1 }
                    continue
                }
                if byte == 96 {
                    let start = i
                    repeat { i += 1 } while i < line.endIndex && line[i] == 96
                    if ticks == 0 { ticks = i - start } else if ticks == i - start { ticks = 0 }
                    blockStart = false
                    continue
                }
                guard ticks == 0, byte == 60 else {
                    if byte != 32 && byte != 9 { blockStart = false }
                    i += 1
                    continue
                }
                if line[i...].starts(with: "<!--".utf8) {
                    inComment = true
                    i += 4
                    continue
                }
                let closing = line[i...].starts(with: close)
                guard closing || (blockStart && line[i...].starts(with: open)) else {
                    blockStart = false
                    i += 1
                    continue
                }
                i += closing ? close.count : open.count
                guard i < line.endIndex, [9, 13, 32, 47, 62].contains(line[i]) else { continue }
                var quote: UInt8?
                while i < line.endIndex {
                    let value = line[i]
                    i += 1
                    if let active = quote {
                        if value == active { quote = nil }
                    } else if value == 34 || value == 39 {
                        quote = value
                    } else if value == 62 {
                        tags.append(closing ? -1 : 1)
                        break
                    }
                }
            }
        }
        return tags
    }

    /// - Parameters:
    ///   - lastBlockOpen: the last block is a fence, or a fold that ends in one, that has not closed while the reply streams.
    ///   - foldBlocks: the blocks of folds the parser already parsed. The body of any other fold is parsed here.
    init(blocks: [MarkdownBlock], lastBlockOpen: Bool, budget: GenUiBudget = .message, foldBlocks: [Int: [MarkdownBlock]] = [:]) {
        self.init(blocks: blocks, lastBlockOpen: lastBlockOpen, budget: budget, foldBlocks: foldBlocks, foldDepth: 0)
    }

    private init(
        blocks: [MarkdownBlock], lastBlockOpen: Bool, budget: GenUiBudget, foldBlocks: [Int: [MarkdownBlock]], foldDepth: Int
    ) {
        remaining = budget
        var depth = foldDepth
        var deepFoldOpen = false
        let lastID = blocks.last?.id
        for block in blocks {
            switch block {
            case .codeBlock(let id, let info, let code):
                guard let fence = Self.cardLanguage(info: info) else { continue }
                let size = code.utf8.count
                guard remaining.cards >= 1, size <= remaining.bytes else { continue }
                remaining.cards -= 1
                remaining.bytes -= size
                cards[id] = Card(language: fence.language, title: GenUiFence.title(fromMeta: fence.meta),
                                 isFinal: !(lastBlockOpen && id == lastID))
            case .details(let id, _, let body, _):
                foldBudgets[id] = remaining
                guard depth < Self.maxFoldDepth else {
                    remaining = .none
                    continue
                }
                // A fold without cards spends nothing, so its body is not parsed. Only the folds in it can end the count.
                if foldBlocks[id] == nil, !Self.mayHoldCards(foldBody: body) {
                    var nested = 0, deepest = 0
                    for tag in Self.foldTags(in: body) {
                        nested = max(0, nested + tag)
                        deepest = max(deepest, nested)
                    }
                    if depth + deepest >= Self.maxFoldDepth { remaining = .none }
                    continue
                }
                // The same cached parse the fold is drawn from.
                let parsed = foldBlocks[id] == nil ? RustRichMarkdownBridge.parseDocumentCached(body) : nil
                let fold = GenUiBlockPlan(
                    blocks: foldBlocks[id] ?? parsed?.blocks ?? [], lastBlockOpen: lastBlockOpen && id == lastID,
                    budget: remaining, foldBlocks: parsed?.detailsChildBlocksByBlockID ?? foldBlocks, foldDepth: depth + 1
                )
                remaining = fold.remaining
                for card in fold.cards.values { cards[-cards.count - 1] = card }
            default:
                for tag in Self.foldTags(in: Self.text(of: block)) {
                    if tag > 0 {
                        depth += 1
                        if depth > Self.maxFoldDepth { deepFoldOpen = true }
                    } else if depth > foldDepth {
                        depth -= 1
                        // RN: the too-deep fold keeps what was left; everything after it gets nothing.
                        if deepFoldOpen, depth <= Self.maxFoldDepth { remaining = .none }
                    }
                }
            }
        }
        // An unclosed deep fold extends through the current streaming chunk.
        if deepFoldOpen { remaining = .none }
    }

    private static func text(of block: MarkdownBlock) -> String {
        switch block {
        case .paragraph(_, let text), .blockquote(_, let text), .heading(_, _, let text): return text
        case .bulletList(_, let items), .orderedList(_, _, let items): return items.joined(separator: "\n")
        case .nestedBulletList(_, let items): return items.map(\.text).joined(separator: "\n")
        case .nestedOrderedList(_, let items): return items.map(\.text).joined(separator: "\n")
        case .details, .table, .mathBlock, .horizontalRule, .codeBlock: return ""
        }
    }
}
