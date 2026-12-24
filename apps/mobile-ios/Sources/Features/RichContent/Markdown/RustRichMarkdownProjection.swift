import Foundation

/// A span with the style bits its case cannot say (see `MarkdownSpanStyles`).
struct RichMarkdownSpan: Equatable {
    var span: MarkdownInlineSpan
    var style: UInt8 = 0

    static func text(_ value: String) -> Self { Self(span: .text(value)) }
}

extension [RichMarkdownSpan] {
    var spans: [MarkdownInlineSpan] { map(\.span) }

    var styles: MarkdownSpanStyles {
        var styles: MarkdownSpanStyles = [:]
        for (index, span) in enumerated() where span.style != 0 { styles[index] = span.style }
        return styles
    }
}

/// Which marker sets the width of a list's marker column.
enum MarkdownListColumns {
    /// For each item, the widest marker of its list. A list ends where an item of an outer level follows.
    static func widestMarkers(levels: [Int], markers: [String]) -> [String] {
        var openLists: [Int] = []
        var widest: [String] = []
        let lists = zip(levels, markers).map { level, marker -> Int in
            openLists.removeLast(max(0, openLists.count - level - 1))
            while openLists.count <= level {
                openLists.append(widest.count)
                widest.append("")
            }
            let list = openLists[level]
            if rank(marker) > rank(widest[list]) { widest[list] = marker }
            return list
        }
        return lists.map { widest[$0] }
    }

    /// Digits have one width, so among numbers the longest is the widest.
    private static func rank(_ marker: String) -> Int {
        switch marker {
        case "": 0
        case "•", "◦", "-": 1
        case "☑", "☐": 2
        default: 2 + marker.count
        }
    }
}

/// Turns the node tree of the Rust parser into the blocks and side tables the feed draws.
struct RustRichMarkdownProjection {
    private typealias Bridge = RustRichMarkdownBridge

    private(set) var document = RustRichMarkdownParsedDocument.empty
    private let sourceMarkdown: String?
    private let preserveSoftBreaks: Bool
    private var nextSyntheticID: Int
    /// The nodes of the top-level block being projected, and the children of each.
    private var nodes: [RustRichMarkdownBlockNodeDTO] = []
    private var children: [[Int]] = []

    init(_ source: RustRichMarkdownDocumentDTO, preserveSoftBreaks: Bool) {
        sourceMarkdown = source.sourceMarkdown
        self.preserveSoftBreaks = preserveSoftBreaks
        nextSyntheticID = max(1, (source.blocks.map(\.id).max() ?? 0) + 1)
        for (index, block) in source.blocks.enumerated() where !block.nodes.isEmpty {
            nodes = Self.separatingDisplayMath(in: block.nodes)
            children = Array(repeating: [], count: nodes.count)
            for (child, node) in nodes.enumerated() {
                if let parent = node.parent, parent < child, children.indices.contains(parent) { children[parent].append(child) }
            }
            let blocks = blocks(at: 0, id: block.id, isLast: index == source.blocks.count - 1)
            document.blocks.append(contentsOf: blocks)
            indentIfLifted(block.nodes[0], id: block.id)
        }
    }

    // MARK: - Math and folds inside containers

    /// The parser leaves `$$` lines of a quote in its paragraph. Each formula on lines of its own becomes a math node there.
    private static func separatingDisplayMath(in nodes: [RustRichMarkdownBlockNodeDTO]) -> [RustRichMarkdownBlockNodeDTO] {
        guard Bridge.rendersMath, nodes.count > 1 else { return nodes }
        var result: [RustRichMarkdownBlockNodeDTO] = []
        var newIndex: [Int] = []
        for node in nodes {
            newIndex.append(result.count)
            let parent = node.parent.flatMap { $0 < newIndex.count - 1 ? newIndex[$0] : nil }
            if case .paragraph(let text) = node.kind, let parent, let parts = mathParts(of: text) {
                switch result[parent].kind {
                case .blockQuote, .listItem:
                    result.append(contentsOf: parts.map { .init(parent: parent, depth: node.depth, kind: $0) })
                    continue
                default: break
                }
            }
            result.append(.init(
                parent: parent, depth: node.depth, kind: node.kind,
                sourceByteStart: node.sourceByteStart, sourceByteEnd: node.sourceByteEnd
            ))
        }
        return result
    }

    /// Nil when no formula is on lines of its own.
    private static func mathParts(of text: RustRichMarkdownTextDTO) -> [RustRichMarkdownNodeKindDTO]? {
        let runs = text.runs
        func isBreak(_ index: Int) -> Bool {
            !runs.indices.contains(index) || runs[index].kind == .softBreak || runs[index].kind == .hardBreak
        }
        guard runs.indices.contains(where: { runs[$0].kind == .displayMath && isBreak($0 - 1) && isBreak($0 + 1) }) else { return nil }
        var parts: [RustRichMarkdownNodeKindDTO] = [], line: [RustRichMarkdownInlineRunDTO] = []
        func finishText() {
            while let last = line.last, last.kind == .softBreak || last.kind == .hardBreak { line.removeLast() }
            if !line.isEmpty {
                parts.append(.paragraph(text: .init(text: text.text, runs: line, links: text.links, mathRanges: text.mathRanges)))
            }
            line = []
        }
        for (index, run) in runs.enumerated() {
            if run.kind == .displayMath, isBreak(index - 1), isBreak(index + 1) {
                finishText()
                parts.append(.mathBlock(tex: Bridge.displayTeX(run, in: text)))
            } else if !(line.isEmpty && isBreak(index)) {
                line.append(run)
            }
        }
        finishText()
        return parts
    }

    /// The widest marker of each list level still open after the last list, until another block closes it.
    private var openListMarkers: [String] = []

    /// The parser lifts math and folds out of a list item to the top level. Their indent in the source tells the item.
    private mutating func indentIfLifted(_ node: RustRichMarkdownBlockNodeDTO, id: Int) {
        switch node.kind {
        case .listBlock: return
        case .mathBlock, .details: break
        default: openListMarkers = []; return
        }
        guard let sourceMarkdown, let start = node.sourceByteStart, start >= 0, start <= sourceMarkdown.utf8.count else { return }
        let bytes = sourceMarkdown.utf8
        let position = bytes.index(bytes.startIndex, offsetBy: start)
        let lineStart = bytes[..<position].lastIndex { $0 == 0x0A || $0 == 0x0D }.map(bytes.index(after:)) ?? bytes.startIndex
        let column = bytes[lineStart...].prefix { $0 == 0x20 || $0 == 0x09 }.reduce(0) { $0 + ($1 == 0x09 ? 4 : 1) }
        var textColumn = 0
        var indent: MarkdownContentIndent?
        for (level, marker) in openListMarkers.enumerated() {
            textColumn += marker.count + 1
            if textColumn <= column { indent = MarkdownContentIndent(level: level, marker: marker) }
        }
        if let indent { document.contentIndentByBlockID[id] = indent } else { openListMarkers = [] }
    }

    // MARK: - Nodes

    /// - Parameter isLast: nothing follows the node in the document, so a fence without its closing line is still open.
    private mutating func blocks(at index: Int, id: Int, isLast: Bool) -> [MarkdownBlock] {
        let node = nodes[index]
        switch node.kind {
        case .paragraph(let text):
            if let pieces = Bridge.splitMixedImageParagraph(
                text, blockID: id, preserveSoftBreaks: preserveSoftBreaks, document: &document
            ) {
                return pieces
            }
            if let imagesMarkdown = Bridge.reconstructedImagesOnlyMarkdown(from: text) {
                return [.paragraph(id: id, text: imagesMarkdown)]
            }
            if text.text.contains("::artifact-template"),
               let sourceMarkdown, let start = node.sourceByteStart, let end = node.sourceByteEnd
            {
                let rawSlice = Bridge.sliceUTF8(sourceMarkdown, byteStart: start, byteEnd: end)
                if !rawSlice.isEmpty { return [.paragraph(id: id, text: rawSlice)] }
            }
            return [.paragraph(id: id, text: storeInline(text, id: id))]

        case .heading(let level, let text):
            return [.heading(id: id, level: max(1, min(6, level)), text: storeInline(text, id: id))]

        case .codeBlock(let language, let code, let fenceClosed):
            if isLast && !fenceClosed { document.trailingFenceOpen = true }
            return [.codeBlock(id: id, language: language, code: code)]

        case .blockQuote(let alert):
            return [quote(at: index, id: id, alert: alert, isLast: isLast, isInList: false)]

        case .listBlock(let ordered, let start):
            return list(at: index, id: id, ordered: ordered, start: max(0, start), isLast: isLast)

        case .listItem:
            return []

        case .table(let alignments, let header, let rows):
            return [table(id: id, alignments: alignments, header: header, rows: rows)]

        case .thematicBreak:
            return [.horizontalRule(id: id)]

        case .mathBlock(let tex):
            guard Bridge.rendersMath else {
                document.inlineSpansByBlockID[id] = [.text(Bridge.mathSource(tex))]
                return [.paragraph(id: id, text: Bridge.mathSource(tex))]
            }
            return [.mathBlock(id: id, latex: tex)]

        case .details(let summary, let summaryText, let open):
            if let summaryText { _ = storeInline(summaryText, id: id) }
            var held: [MarkdownBlock] = []
            for child in children[index] {
                let childID = nextSyntheticID
                nextSyntheticID += 1
                held.append(contentsOf: blocks(at: child, id: childID, isLast: false))
            }
            document.detailsChildBlocksByBlockID[id] = held
            return [.details(id: id, summary: summary, body: "", initiallyOpen: open)]
        }
    }

    /// Stores a block's spans and returns its text.
    private mutating func storeInline(_ text: RustRichMarkdownTextDTO, id: Int) -> String {
        storeInline(Bridge.richSpans(text, preserveSoftBreaks: preserveSoftBreaks), id: id, fallback: InlineMarkScanner.strip(text.text))
    }

    private mutating func storeInline(_ spans: [RichMarkdownSpan], id: Int, fallback: String) -> String {
        document.inlineSpansByBlockID[id] = spans.spans
        let styles = spans.styles
        if !styles.isEmpty { document.inlineStylesByBlockID[id] = styles }
        return Bridge.flattenedText(from: spans.spans, fallback: fallback)
    }

    private mutating func table(
        id: Int, alignments: [MarkdownTableAlignment], header: [RustRichMarkdownTextDTO], rows: [[RustRichMarkdownTextDTO]]
    ) -> MarkdownBlock {
        let headerSpans = header.map { Bridge.richSpans($0, preserveSoftBreaks: preserveSoftBreaks) }
        let rowSpans = rows.map { row in row.map { Bridge.richSpans($0, preserveSoftBreaks: preserveSoftBreaks) } }
        document.tableAlignmentsByBlockID[id] = alignments
        document.tableCellSpansByBlockID[id] = RustRichTableCellSpans(
            headerSpans: headerSpans.map(\.spans), rowSpans: rowSpans.map { $0.map(\.spans) },
            headerStyles: headerSpans.map(\.styles), rowStyles: rowSpans.map { $0.map(\.styles) }
        )
        let headerText = zip(header, headerSpans).map { Bridge.flattenedText(from: $1.spans, fallback: InlineMarkScanner.strip($0.text)) }
        let rowText = zip(rows, rowSpans).map { row, spans in
            zip(row, spans).map { Bridge.flattenedText(from: $1.spans, fallback: InlineMarkScanner.strip($0.text)) }
        }
        return .table(id: id, headers: headerText, rows: rowText)
    }

    // MARK: - Containers

    /// Whether a list item or quote has to show the node as a block of its own; anything else reads well as text.
    private func isBlockContent(_ kind: RustRichMarkdownNodeKindDTO) -> Bool {
        switch kind {
        case .codeBlock, .table, .details, .blockQuote: true
        case .mathBlock: Bridge.rendersMath
        case .paragraph, .heading, .listBlock, .listItem, .thematicBreak: false
        }
    }

    /// Text after a nested list counts too, since a list in one piece has the text of an item before the lists in it.
    private func listNeedsPieces(_ list: Int) -> Bool {
        children[list].contains { item in
            var hasSublist = false
            return children[item].contains { child in
                if case .listBlock = nodes[child].kind {
                    hasSublist = true
                    return listNeedsPieces(child)
                }
                return hasSublist || isBlockContent(nodes[child].kind)
            }
        }
    }

    /// The quote as text, and when it holds a list or another block its content as blocks too. A quote in a list item always
    /// has its content as blocks: the text view that draws plain quotes cannot indent them under the item.
    private mutating func quote(
        at index: Int, id: Int, alert: RustGithubAlertKind?, isLast: Bool, isInList: Bool
    ) -> MarkdownBlock {
        if let alert { document.blockquoteAlertByBlockID[id] = alert }
        let quoted = Bridge.quotedSpans(nodes: nodes, ancestorIndex: index, preserveSoftBreaks: preserveSoftBreaks)
        let text = storeInline(quoted, id: id, fallback: "")
        let holdsBlocks = isInList || children[index].contains { child in
            if case .listBlock = nodes[child].kind { return true }
            return isBlockContent(nodes[child].kind)
        }
        if holdsBlocks {
            var held: [MarkdownBlock] = []
            for child in children[index] {
                let isLastChild = isLast && child == children[index].last
                held.append(contentsOf: blocks(at: child, id: Self.pieceID(in: id, node: child), isLast: isLastChild))
            }
            document.containerChildBlocksByBlockID[id] = held
        }
        return .blockquote(id: id, text: text)
    }

    /// One entry of a list, in drawing order: the text of an item, more text of the item before it (no marker), or a block.
    private struct ListEntry {
        let level: Int
        let number: Int
        let marker: String
        let spans: [RichMarkdownSpan]
        /// The node the entry starts at, which names its piece.
        let node: Int
        var isBlock = false
    }

    /// The list with all content as the text of its items, and when it holds other blocks also the pieces to draw.
    private mutating func list(at index: Int, id: Int, ordered: Bool, start: Int, isLast: Bool) -> [MarkdownBlock] {
        var entries: [ListEntry] = []
        collect(list: index, ordered: ordered, start: start, level: 0, splitsBlocks: false, into: &entries)
        guard !entries.isEmpty else { return [] }
        let texts = store(entries, id: id)
        let isNested = entries.contains { $0.level > 0 }
        let list: MarkdownBlock = if ordered {
            isNested ? Self.orderedList(entries, texts: texts, id: id) : .orderedList(id: id, startIndex: start, items: texts)
        } else {
            // A task's checkbox is its marker, and only the nested form is drawn with the item's own marker everywhere.
            isNested || entries.contains { $0.marker != "•" }
                ? Self.bulletList(entries, texts: texts, id: id) : .bulletList(id: id, items: texts)
        }
        // Only a list of the top level: the text of one in a quote or fold is not where lifted math belongs.
        if index == 0 {
            let markers = MarkdownListColumns.widestMarkers(levels: entries.map(\.level), markers: entries.map(\.marker))
            openListMarkers = zip(entries, markers).reduce(into: []) { open, item in
                open = Array(open.prefix(item.0.level)) + [item.1]
            }
        }
        guard listNeedsPieces(index) else { return [list] }

        var parts: [ListEntry] = []
        collect(list: index, ordered: ordered, start: start, level: 0, splitsBlocks: true, into: &parts)
        let columns = MarkdownListColumns.widestMarkers(levels: parts.map(\.level), markers: parts.map(\.marker))
        var pieces: [MarkdownBlock] = []
        var position = 0
        while position < parts.count {
            let part = parts[position]
            let pieceID = Self.pieceID(in: id, node: part.node)
            if part.isBlock {
                let isLastPart = isLast && position == parts.count - 1
                let held: [MarkdownBlock] = if case .blockQuote(let alert) = nodes[part.node].kind {
                    [quote(at: part.node, id: pieceID, alert: alert, isLast: isLastPart, isInList: true)]
                } else {
                    blocks(at: part.node, id: pieceID, isLast: isLastPart)
                }
                for block in held {
                    document.contentIndentByBlockID[block.id] = MarkdownContentIndent(level: part.level, marker: columns[position])
                    pieces.append(block)
                }
                position += 1
                continue
            }
            let end = parts[position...].firstIndex(where: \.isBlock) ?? parts.count
            let run = Array(parts[position..<end])
            let runTexts = store(run, id: pieceID)
            document.listItemColumnMarkersByBlockID[pieceID] = Array(columns[position..<end])
            pieces.append(
                ordered ? Self.orderedList(run, texts: runTexts, id: pieceID) : Self.bulletList(run, texts: runTexts, id: pieceID)
            )
            position = end
        }
        document.containerChildBlocksByBlockID[id] = pieces
        return [list]
    }

    private static func orderedList(_ entries: [ListEntry], texts: [String], id: Int) -> MarkdownBlock {
        .nestedOrderedList(id: id, items: zip(entries, texts).map {
            MarkdownOrderedListItem(indentLevel: $0.level, number: $0.number, text: $1)
        })
    }

    private static func bulletList(_ entries: [ListEntry], texts: [String], id: Int) -> MarkdownBlock {
        .nestedBulletList(id: id, items: zip(entries, texts).map { MarkdownListItem(indentLevel: $0.level, text: $1) })
    }

    /// Stores the entries' spans and markers and returns their texts.
    private mutating func store(_ entries: [ListEntry], id: Int) -> [String] {
        document.listItemSpansByBlockID[id] = entries.map(\.spans.spans)
        document.listItemMarkersByBlockID[id] = entries.map(\.marker)
        let styles = entries.map(\.spans.styles)
        if styles.contains(where: { !$0.isEmpty }) { document.listItemStylesByBlockID[id] = styles }
        return entries.map { Bridge.flattenedText(from: $0.spans.spans, fallback: "") }
    }

    private func collect(
        list: Int, ordered: Bool, start: Int, level: Int, splitsBlocks: Bool, into entries: inout [ListEntry]
    ) {
        var number = start
        for item in children[list] {
            guard case .listItem(let checked) = nodes[item].kind else { continue }
            let checkbox = checked.map { $0 ? "☑" : "☐" }
            let marker = ordered ? "\(number)." : checkbox ?? (level % 2 == 0 ? "•" : "◦")
            let prefix: [RichMarkdownSpan] = ordered ? checkbox.map { [.text("\($0) ")] } ?? [] : []
            var spans = prefix, node = item, isFirst = true

            func finishText(_ entries: inout [ListEntry]) {
                guard isFirst || !spans.isEmpty else { return }
                entries.append(ListEntry(
                    level: level, number: ordered ? number : 0, marker: isFirst ? marker : "", spans: spans, node: node
                ))
                spans = []
                isFirst = false
            }
            func append(_ next: [RichMarkdownSpan]) {
                guard !next.isEmpty else { return }
                if spans.count > (isFirst ? prefix.count : 0) { spans.append(.text("\n")) }
                spans.append(contentsOf: next)
            }

            var sublists: [Int] = []
            for child in children[item] {
                let kind = nodes[child].kind
                if case .listBlock(let childOrdered, let childStart) = kind {
                    guard splitsBlocks else { sublists.append(child); continue }
                    finishText(&entries)
                    collect(
                        list: child, ordered: childOrdered, start: max(0, childStart), level: level + 1,
                        splitsBlocks: true, into: &entries
                    )
                } else if splitsBlocks, isBlockContent(kind) {
                    finishText(&entries)
                    entries.append(ListEntry(level: level, number: 0, marker: "", spans: [], node: child, isBlock: true))
                } else {
                    if !isFirst, spans.isEmpty { node = child }
                    if case .blockQuote = kind {
                        append(Bridge.quotedSpans(nodes: nodes, ancestorIndex: child, preserveSoftBreaks: preserveSoftBreaks))
                    } else {
                        append(Bridge.inlineFallback(for: kind, preserveSoftBreaks: preserveSoftBreaks))
                    }
                }
            }
            finishText(&entries)
            for sublist in sublists {
                guard case .listBlock(let childOrdered, let childStart) = nodes[sublist].kind else { continue }
                collect(
                    list: sublist, ordered: childOrdered, start: max(0, childStart), level: level + 1,
                    splitsBlocks: false, into: &entries
                )
            }
            number += 1
        }
    }

    // MARK: - Piece ids

    private static let pieceBase = 1 << 40

    /// An id for a block held by a list or quote, made from the outermost block's id and the node, so it stays the same
    /// while a reply streams. The range is below the ids of paragraphs split around images, and small enough that
    /// splitting such a piece around its own images does not overflow.
    static func pieceID(in container: Int, node: Int) -> Int {
        let outermost = container <= -pieceBase ? (-container - pieceBase) >> 20 : container
        return -(pieceBase + (outermost & 0xF_FFFF) << 20 + (node & 0xF_FFFF))
    }
}

extension RustRichMarkdownParsedDocument {
    /// `blocks` with every list that holds more than text replaced by its pieces. A quote stays one block, since its
    /// content is drawn inside its surface.
    public var renderBlocks: [MarkdownBlock] { expandingLists(in: blocks) }

    func expandingLists(in blocks: [MarkdownBlock]) -> [MarkdownBlock] {
        guard !containerChildBlocksByBlockID.isEmpty else { return blocks }
        return blocks.flatMap { block in
            if case .blockquote = block { return [block] }
            return containerChildBlocksByBlockID[block.id] ?? [block]
        }
    }

    /// The document of blocks held by one of this document's blocks.
    func child(blocks: [MarkdownBlock], trailingFenceOpen: Bool) -> Self {
        var child = self
        child.blocks = blocks
        child.trailingFenceOpen = trailingFenceOpen
        return child
    }
}
