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
/// block. Native draws no <details> folds (their tags stay text), so a fold's cards are simply counted where they stand.
/// RN's fold depth bound holds too: after a fold nested deeper than 8 closes, nothing more is counted.
struct GenUiBlockPlan: Equatable {
    struct Card: Equatable {
        let language: String
        let title: String?
        let isFinal: Bool
    }

    static let maxFoldDepth = 8

    private(set) var cards: [Int: Card] = [:]
    private(set) var remaining: GenUiBudget

    /// Whether any fence could open a card, so messages without one skip the plan (and its <details> scan) on every
    /// streamed token.
    static func mayHoldCards(_ blocks: [MarkdownBlock]) -> Bool {
        blocks.contains { block in
            if case .codeBlock(_, let info, _) = block { return cardLanguage(info: info) != nil }
            return false
        }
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

    /// <details> and </details> tags in a block of text, in order: +1 opens, -1 closes.
    static func foldTags(in text: String) -> [Int] {
        let units = Array(text.utf16)
        let open = Array("<details".utf16), close = Array("</details".utf16)
        func matches(_ literal: [UInt16], at index: Int) -> Bool {
            guard index + literal.count <= units.count else { return false }
            for offset in literal.indices {
                var unit = units[index + offset]
                if unit >= 0x41 && unit <= 0x5A { unit += 32 }
                if unit != literal[offset] { return false }
            }
            let end = index + literal.count
            // RN's /^<\/?details\b/: a word character must not follow.
            guard end < units.count else { return true }
            let next = units[end]
            return !((next >= 0x30 && next <= 0x39) || (next >= 0x41 && next <= 0x5A) || (next >= 0x61 && next <= 0x7A) || next == 0x5F)
        }
        var tags: [Int] = []
        var index = 0
        while index < units.count {
            if units[index] == 0x3C {
                if matches(open, at: index) { tags.append(1) } else if matches(close, at: index) { tags.append(-1) }
            }
            index += 1
        }
        return tags
    }

    /// - Parameter lastBlockOpen: the last block is a fence that has not closed while the reply streams.
    init(blocks: [MarkdownBlock], lastBlockOpen: Bool, budget: GenUiBudget = .message) {
        remaining = budget
        var depth = 0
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
            default:
                for tag in Self.foldTags(in: Self.text(of: block)) {
                    if tag > 0 {
                        depth += 1
                        if depth > Self.maxFoldDepth { deepFoldOpen = true }
                    } else if depth > 0 {
                        depth -= 1
                        // RN: the too-deep fold keeps what was left; everything after it gets nothing.
                        if deepFoldOpen, depth <= Self.maxFoldDepth { remaining = .none }
                    }
                }
            }
        }
    }

    private static func text(of block: MarkdownBlock) -> String {
        switch block {
        case .paragraph(_, let text), .blockquote(_, let text), .heading(_, _, let text): return text
        case .bulletList(_, let items), .orderedList(_, _, let items): return items.joined(separator: "\n")
        case .nestedBulletList(_, let items): return items.map(\.text).joined(separator: "\n")
        case .nestedOrderedList(_, let items): return items.map(\.text).joined(separator: "\n")
        case .table, .horizontalRule, .codeBlock: return ""
        }
    }
}

