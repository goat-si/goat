import Foundation

/// Bitmask constants matching `crates/goat2-client-markdown/src/model.rs` (`STYLE_*`).
public enum RustRichMarkdownStyle {
    public static let strong: UInt8 = 1
    public static let emphasis: UInt8 = 2
    public static let strikethrough: UInt8 = 4
    public static let code: UInt8 = 8
}

/// Platform-independent mirror of `FfiMarkdownGithubAlertKind`.
public enum RustGithubAlertKind: String, Sendable, Equatable, Hashable {
    case note
    case tip
    case important
    case warning
    case caution

    public var label: String { label(locale: GoatL10n.activeLocale) }

    public func label(locale: Locale) -> String {
        switch self {
        case .note: return "Note"
        case .tip: return "Tip"
        case .important: return "Important"
        case .warning: return "Warning"
        case .caution: return "Caution"
        }
    }
}

/// Platform-independent mirror of `FfiRichMarkdownRunKind`.
public enum RustRichMarkdownRunKindDTO: Sendable, Equatable, Hashable {
    case text
    case code
    case softBreak
    case hardBreak
    case image
    case inlineMath
    case displayMath
}

/// Platform-independent mirror of `FfiMarkdownLinkTarget`.
public enum RustRichMarkdownLinkTargetDTO: Sendable, Equatable, Hashable {
    case web(url: String)
    case email(address: String)
    case thread(threadID: String)
    case citation(href: String)
    case context(href: String)
    case file(path: String, line: Int?)
    case anchor(fragment: String)
    case relative(href: String)
    case blocked(isDangerous: Bool)
}

/// Platform-independent mirror of `FfiMarkdownLink`.
public struct RustRichMarkdownLinkDTO: Sendable, Equatable, Hashable {
    public let href: String
    public let target: RustRichMarkdownLinkTargetDTO

    public init(href: String, target: RustRichMarkdownLinkTargetDTO) {
        self.href = href
        self.target = target
    }
}

/// Platform-independent mirror of `FfiRichMarkdownMathRange`.
public struct RustRichMarkdownMathRangeDTO: Sendable, Equatable, Hashable {
    public let displayMode: Bool
    public let tex: String

    public init(displayMode: Bool, tex: String) {
        self.displayMode = displayMode
        self.tex = tex
    }
}

/// Platform-independent mirror of `FfiRichMarkdownInlineRun`.
public struct RustRichMarkdownInlineRunDTO: Sendable, Equatable, Hashable {
    public let kind: RustRichMarkdownRunKindDTO
    public let style: UInt8
    public let linkIndex: Int?
    public let imageIndex: Int?
    public let mathIndex: Int?
    public let byteStart: Int
    public let byteEnd: Int

    public init(
        kind: RustRichMarkdownRunKindDTO,
        style: UInt8,
        linkIndex: Int?,
        imageIndex: Int?,
        mathIndex: Int?,
        byteStart: Int,
        byteEnd: Int
    ) {
        self.kind = kind
        self.style = style
        self.linkIndex = linkIndex
        self.imageIndex = imageIndex
        self.mathIndex = mathIndex
        self.byteStart = byteStart
        self.byteEnd = byteEnd
    }
}

/// Platform-independent mirror of `FfiRichMarkdownText`.
public struct RustRichMarkdownTextDTO: Sendable, Equatable, Hashable {
    public let text: String
    public let runs: [RustRichMarkdownInlineRunDTO]
    public let links: [RustRichMarkdownLinkDTO]
    public let mathRanges: [RustRichMarkdownMathRangeDTO]
    public let sourceByteStart: Int?
    public let sourceByteEnd: Int?

    public init(
        text: String,
        runs: [RustRichMarkdownInlineRunDTO],
        links: [RustRichMarkdownLinkDTO],
        mathRanges: [RustRichMarkdownMathRangeDTO],
        sourceByteStart: Int? = nil,
        sourceByteEnd: Int? = nil
    ) {
        self.text = text
        self.runs = runs
        self.links = links
        self.mathRanges = mathRanges
        self.sourceByteStart = sourceByteStart
        self.sourceByteEnd = sourceByteEnd
    }
}

/// Platform-independent mirror of `FfiRichMarkdownNodeKind`.
public enum RustRichMarkdownNodeKindDTO: Sendable, Equatable {
    case paragraph(text: RustRichMarkdownTextDTO)
    case heading(level: Int, text: RustRichMarkdownTextDTO)
    case codeBlock(language: String?, code: String, fenceClosed: Bool)
    case blockQuote(alert: RustGithubAlertKind?)
    case listBlock(ordered: Bool, start: Int)
    case listItem(taskChecked: Bool?)
    case table(alignments: [MarkdownTableAlignment], header: [RustRichMarkdownTextDTO], rows: [[RustRichMarkdownTextDTO]])
    case thematicBreak
    case mathBlock(tex: String)
    case details(summary: String, summaryText: RustRichMarkdownTextDTO? = nil, open: Bool)
}

/// Platform-independent mirror of `FfiRichMarkdownBlockNode`.
public struct RustRichMarkdownBlockNodeDTO: Sendable, Equatable {
    public let parent: Int?
    public let depth: Int
    public let kind: RustRichMarkdownNodeKindDTO
    public let sourceByteStart: Int?
    public let sourceByteEnd: Int?

    public init(
        parent: Int?,
        depth: Int,
        kind: RustRichMarkdownNodeKindDTO,
        sourceByteStart: Int? = nil,
        sourceByteEnd: Int? = nil
    ) {
        self.parent = parent
        self.depth = depth
        self.kind = kind
        self.sourceByteStart = sourceByteStart
        self.sourceByteEnd = sourceByteEnd
    }
}

/// Platform-independent mirror of `FfiRichMarkdownBlock`.
public struct RustRichMarkdownBlockDTO: Sendable, Equatable {
    public let id: Int
    public let nodes: [RustRichMarkdownBlockNodeDTO]

    public init(id: Int, nodes: [RustRichMarkdownBlockNodeDTO]) {
        self.id = id
        self.nodes = nodes
    }
}

/// Platform-independent mirror of `FfiRichMarkdownDocument`.
public struct RustRichMarkdownDocumentDTO: Sendable, Equatable {
    public let blocks: [RustRichMarkdownBlockDTO]
    public let sourceMarkdown: String?

    public init(blocks: [RustRichMarkdownBlockDTO], sourceMarkdown: String? = nil) {
        self.blocks = blocks
        self.sourceMarkdown = sourceMarkdown
    }
}

/// The `RustRichMarkdownStyle` bits a span has beyond what its `MarkdownInlineSpan` case says, by span index: bold and
/// italic on struck text, code on a link's label. Spans without extra bits have no entry.
public typealias MarkdownSpanStyles = [Int: UInt8]

/// Pre-parsed table cell spans for zero-reparse SwiftUI table rendering.
public struct RustRichTableCellSpans: Sendable, Equatable {
    public let headerSpans: [[MarkdownInlineSpan]]
    public let rowSpans: [[[MarkdownInlineSpan]]]
    public var headerStyles: [MarkdownSpanStyles] = []
    public var rowStyles: [[MarkdownSpanStyles]] = []
}

/// Where a block inside a list item starts: under the text of an item at `level`, whose list's widest marker is `marker`.
public struct MarkdownContentIndent: Sendable, Equatable, Hashable {
    public let level: Int
    public let marker: String

    public init(level: Int, marker: String) {
        self.level = level
        self.marker = marker
    }
}

/// Projected rich Markdown document ready for `ThreadMarkdownRendererView`.
public struct RustRichMarkdownParsedDocument: Sendable, Equatable {
    public internal(set) var blocks: [MarkdownBlock]
    public let tableAlignmentsByBlockID: [Int: [MarkdownTableAlignment]]
    public let inlineSpansByBlockID: [Int: [MarkdownInlineSpan]]
    public let listItemSpansByBlockID: [Int: [[MarkdownInlineSpan]]]
    public let listItemMarkersByBlockID: [Int: [String]]
    public let tableCellSpansByBlockID: [Int: RustRichTableCellSpans]
    public let detailsChildBlocksByBlockID: [Int: [MarkdownBlock]]
    public let blockquoteAlertByBlockID: [Int: RustGithubAlertKind]
    public internal(set) var trailingFenceOpen: Bool
    public var inlineStylesByBlockID: [Int: MarkdownSpanStyles] = [:]
    public var listItemStylesByBlockID: [Int: [MarkdownSpanStyles]] = [:]
    /// The widest marker of each item's list, for a list drawn in pieces: a piece alone does not know the others' markers.
    public var listItemColumnMarkersByBlockID: [Int: [String]] = [:]
    /// The blocks of a list or quote that holds more than text, in order. Its own block keeps the flattened text.
    public var containerChildBlocksByBlockID: [Int: [MarkdownBlock]] = [:]
    /// The indent of blocks that belong to a list item.
    public var contentIndentByBlockID: [Int: MarkdownContentIndent] = [:]

    public static let empty = RustRichMarkdownParsedDocument(
        blocks: [],
        tableAlignmentsByBlockID: [:],
        inlineSpansByBlockID: [:],
        listItemSpansByBlockID: [:],
        listItemMarkersByBlockID: [:],
        tableCellSpansByBlockID: [:],
        detailsChildBlocksByBlockID: [:],
        blockquoteAlertByBlockID: [:],
        trailingFenceOpen: false
    )

    /// `blocks` with every list that holds more than text replaced by its pieces.
    public var renderBlocks: [MarkdownBlock] { blocks }

    /// The document of blocks held by one of this document's blocks.
    func child(blocks: [MarkdownBlock], trailingFenceOpen: Bool) -> Self {
        var child = self
        child.blocks = blocks
        child.trailingFenceOpen = trailingFenceOpen
        return child
    }
}
