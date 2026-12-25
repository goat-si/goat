import SwiftUI
#if canImport(UIKit)
import UIKit
typealias ThreadMarkdownPlatformFont = UIFont
typealias ThreadMarkdownPlatformColor = UIColor
#elseif canImport(AppKit)
import AppKit
typealias ThreadMarkdownPlatformFont = NSFont
typealias ThreadMarkdownPlatformColor = NSColor
#endif

/// One text-selectable markdown unit inside a contiguous prose group.
enum ThreadMarkdownProseEntry: Equatable, Sendable {
    case block(MarkdownBlock)
    /// Markdown prose fragment split out around a `::artifact-template{...}` card.
    case syntheticParagraph(id: String, text: String)

    var stableID: String {
        switch self {
        case .block(let block): return "b-\(block.id)"
        case .syntheticParagraph(let id, _): return id
        }
    }
}

/// Top-level render segment produced by grouping consecutive text-selectable blocks while
/// preserving interactive/non-prose SwiftUI blocks between prose segments.
enum ThreadMarkdownRenderSegment: Identifiable, Equatable {
    case proseGroup(id: String, entries: [ThreadMarkdownProseEntry])
    case block(MarkdownBlock)
    case images(id: String, images: [ThreadMarkdownImage])
    case artifactTemplate(id: String, template: ThreadArtifactTemplate)

    var id: String {
        switch self {
        case .proseGroup(let id, _): return id
        case .block(let block): return "block-\(block.id)"
        case .images(let id, _): return id
        case .artifactTemplate(let id, _): return id
        }
    }
}

/// Stable palette fingerprint for prose `NSAttributedString` caching.
struct ThreadMarkdownPaletteKey: Hashable, Sendable {
    let foreground: GoatHexColor
    let foregroundMuted: GoatHexColor
    let focus: GoatHexColor
    let iconMuted: GoatHexColor
    let card: GoatHexColor
    let groupedCard: GoatHexColor
    let inlineCodeBg: GoatHexColor
    let marks: GoatMarkKey

    init(palette: GoatColorPalette, insideBorderedSurface: Bool, ink: GoatHexColor? = nil) {
        self.foreground = ink ?? palette.foreground
        self.foregroundMuted = palette.foregroundMuted
        self.focus = palette.focus
        self.iconMuted = palette.iconMuted
        self.card = palette.card
        self.groupedCard = palette.groupedCard
        self.marks = GoatMarkKey(palette)
        self.inlineCodeBg = insideBorderedSurface
            ? ThreadRNFeedStyle.userBubbleInlineCodeBg(for: palette)
            : ThreadRNFeedStyle.mdCodeBg(for: palette)
    }
}

/// Exact key for cached unified prose `NSAttributedString` builds, keyed by
/// `(segmentHash, paletteKey, fontSize, maxWidth)` plus collision-free equality over content.
struct ThreadMarkdownProseCacheKey: Hashable, Sendable {
    let segmentHash: Int
    let entries: [ThreadMarkdownProseEntry]
    let precomputedDigest: Int
    let paletteKey: ThreadMarkdownPaletteKey
    let fontSize: CGFloat
    let maxWidthBucket: Int
    let isMutedProse: Bool
    let insideBorderedSurface: Bool
    let canOpenFeedFile: Bool
    let canOpenFeedMedia: Bool
    let workspaceRoot: String?

    /// Everything but the text is the same, so equal blocks look equal.
    func hasSameStyle(as other: Self) -> Bool {
        precomputedDigest == other.precomputedDigest && paletteKey == other.paletteKey && fontSize == other.fontSize
            && maxWidthBucket == other.maxWidthBucket && isMutedProse == other.isMutedProse
            && insideBorderedSurface == other.insideBorderedSurface && canOpenFeedFile == other.canOpenFeedFile
            && canOpenFeedMedia == other.canOpenFeedMedia && workspaceRoot == other.workspaceRoot
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(segmentHash)
        hasher.combine(precomputedDigest)
        hasher.combine(paletteKey)
        hasher.combine(fontSize)
        hasher.combine(maxWidthBucket)
        hasher.combine(isMutedProse)
        hasher.combine(insideBorderedSurface)
        hasher.combine(canOpenFeedFile)
        hasher.combine(canOpenFeedMedia)
        hasher.combine(workspaceRoot)
    }
}

/// Output of building a contiguous selectable prose segment.
struct ThreadMarkdownProseRenderResult {
    let attributedString: NSAttributedString
    let menusByKey: [String: ThreadFeedLinkMenu]
    let menuOnlyLinks: Set<String>
    let cacheKey: ThreadMarkdownProseCacheKey
}

/// Bounded `@MainActor` LRU cache for unified prose `NSAttributedString` results so 120Hz scrolling
/// never rebuilds identical attributed strings and active `UITextView` selections stay undisturbed.
@MainActor
final class ThreadMarkdownProseLRUCache {
    private let capacity: Int
    private var storage: [ThreadMarkdownProseCacheKey: (value: ThreadMarkdownProseRenderResult, stamp: UInt64)] = [:]
    private var accessClock: UInt64 = 0
    private var hits: Int = 0
    private var misses: Int = 0
    private var observerTokens: [CacheNotificationToken] = []

    init(capacity: Int = 512) {
        self.capacity = max(32, capacity)
        #if canImport(UIKit)
        let memToken = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(memToken))
        #endif
        let trimToken = NotificationCenter.default.addObserver(
            forName: .goatVolatileCachesShouldTrim,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(trimToken))
    }

    func get(_ key: ThreadMarkdownProseCacheKey) -> ThreadMarkdownProseRenderResult? {
        guard let entry = storage[key] else {
            misses += 1
            return nil
        }
        hits += 1
        accessClock &+= 1
        storage[key] = (value: entry.value, stamp: accessClock)
        return entry.value
    }

    func set(_ key: ThreadMarkdownProseCacheKey, value: ThreadMarkdownProseRenderResult) {
        accessClock &+= 1
        storage[key] = (value: value, stamp: accessClock)
        if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
            storage.removeValue(forKey: evicted)
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        (hits, misses, storage.count)
    }

    func reset() {
        storage.removeAll()
        accessClock = 0
        hits = 0
        misses = 0
    }

    func trimMemory() {
        storage.removeAll()
    }
}

/// Key for cached `SelectableMarkdownTextView` measured sizes across `LazyVStack` scroll-out/in cycles.
struct SelectableMarkdownSizeCacheKey: Hashable, Sendable {
    let proseCacheKey: ThreadMarkdownProseCacheKey
    let widthBucket: Int
    let shrinkWrapsWidth: Bool
}

/// Bounded `@MainActor` LRU cache for measured `SelectableMarkdownTextView` sizes (capacity 1,024)
/// so SwiftUI layout probes and `LazyVStack` scroll-in return in O(1) without touching TextKit 2.
@MainActor
final class SelectableMarkdownSizeCache {
    static let shared = SelectableMarkdownSizeCache(capacity: 1_024)

    private let capacity: Int
    private var storage: [SelectableMarkdownSizeCacheKey: (value: CGSize, stamp: UInt64)] = [:]
    private var accessClock: UInt64 = 0
    private var hits: Int = 0
    private var misses: Int = 0
    private var observerTokens: [CacheNotificationToken] = []

    init(capacity: Int = 1_024) {
        self.capacity = max(32, capacity)
        #if canImport(UIKit)
        let memToken = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(memToken))
        #endif
        let trimToken = NotificationCenter.default.addObserver(
            forName: .goatVolatileCachesShouldTrim,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.trimMemory()
            }
        }
        observerTokens.append(CacheNotificationToken(trimToken))
    }

    func get(_ key: SelectableMarkdownSizeCacheKey) -> CGSize? {
        guard let entry = storage[key] else {
            misses += 1
            return nil
        }
        hits += 1
        accessClock &+= 1
        storage[key] = (value: entry.value, stamp: accessClock)
        return entry.value
    }

    func set(_ key: SelectableMarkdownSizeCacheKey, value: CGSize) {
        accessClock &+= 1
        storage[key] = (value: value, stamp: accessClock)
        if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
            storage.removeValue(forKey: evicted)
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        (hits, misses, storage.count)
    }

    func reset() {
        storage.removeAll()
        accessClock = 0
        hits = 0
        misses = 0
    }

    func trimMemory() {
        storage.removeAll()
    }
}

/// Groups consecutive text-selectable markdown blocks (`.heading`, `.paragraph`, `.bulletList`,
/// `.orderedList`, `.nestedBulletList`, `.nestedOrderedList`, `.blockquote`) into one contiguous
/// prose segment and caches unified `NSAttributedString` builds.
enum ThreadMarkdownProseGroupBuilder {
    @MainActor
    static let cache = ThreadMarkdownProseLRUCache(capacity: 512)

    @MainActor
    static func cacheStats() -> (hits: Int, misses: Int, count: Int) {
        cache.stats()
    }

    @MainActor
    static func resetCacheForTesting() {
        cache.reset()
        SelectableMarkdownSizeCache.shared.reset()
        #if canImport(UIKit)
        GoatSelectableProseUITextViewPool.shared.reset()
        #endif
    }

    @MainActor
    static func trimMemory() {
        cache.trimMemory()
        SelectableMarkdownSizeCache.shared.trimMemory()
        #if canImport(UIKit)
        GoatSelectableProseUITextViewPool.shared.trimMemory()
        #endif
    }

    /// Collapses consecutive text-selectable blocks into `.proseGroup` segments while keeping
    /// `.codeBlock`, `.table`, `.details`, `.mathBlock`, `.horizontalRule`, image-only paragraphs,
    /// and `::artifact-template` cards as standalone SwiftUI views between prose segments.
    ///
    /// A paragraph with parsed spans is known to be text: its images are already in blocks of their own, and its text has
    /// lost the backticks that mark code, so image syntax in it must not be drawn.
    ///
    /// A quote in `containerIDs` holds more than text, so it is a view of its own.
    nonisolated static func group(
        blocks: [MarkdownBlock], inlineSpansByBlockID: [Int: [MarkdownInlineSpan]] = [:], containerIDs: Set<Int> = []
    ) -> [ThreadMarkdownRenderSegment] {
        guard !blocks.isEmpty else { return [] }
        var segments: [ThreadMarkdownRenderSegment] = []
        segments.reserveCapacity(blocks.count)
        var proseBuffer: [ThreadMarkdownProseEntry] = []

        func flushProse() {
            guard !proseBuffer.isEmpty else { return }
            let firstID = proseBuffer[0].stableID
            // Keep identity anchored to the first block so streaming appends do not recreate UITextView
            // or drop open media previews / active selection handles.
            let segmentID = "prose-\(firstID)"
            segments.append(.proseGroup(id: segmentID, entries: proseBuffer))
            proseBuffer.removeAll(keepingCapacity: true)
        }

        /// Adds a paragraph with its images drawn between its words; false when it has no image to draw.
        func appendMixed(_ text: String, id: String) -> Bool {
            guard let pieces = ThreadMarkdownMixedImages.pieces(of: text) else { return false }
            for (offset, piece) in pieces.enumerated() {
                switch piece {
                case .text(let between):
                    // The first fragment keeps the paragraph's id, so a streaming paragraph keeps its view.
                    proseBuffer.append(.syntheticParagraph(id: offset == 0 ? id : "\(id)-\(offset)", text: between))
                case .images(let images):
                    flushProse()
                    segments.append(.images(id: "images-\(id)-\(offset)", images: images))
                }
            }
            return true
        }

        for block in blocks {
            switch block {
            case .blockquote(let id, _) where containerIDs.contains(id):
                flushProse()
                segments.append(.block(block))

            case .heading, .bulletList, .nestedBulletList, .orderedList, .nestedOrderedList, .blockquote:
                proseBuffer.append(.block(block))

            case .paragraph(let id, let text):
                let isParsedText = inlineSpansByBlockID[id] != nil
                if !isParsedText, let images = ThreadMarkdownImage.imagesOnly(in: text) {
                    flushProse()
                    segments.append(.images(id: "images-\(id)", images: images))
                } else if let templateSegments = ThreadArtifactTemplate.segments(in: text) {
                    for (offset, segment) in templateSegments.enumerated() {
                        switch segment {
                        case .markdown(let markdownText):
                            if !appendMixed(markdownText, id: "tpl-md-\(id)-\(offset)") {
                                proseBuffer.append(.syntheticParagraph(id: "tpl-md-\(id)-\(offset)", text: markdownText))
                            }
                        case .template(let template):
                            flushProse()
                            segments.append(.artifactTemplate(id: "tpl-\(id)-\(offset)", template: template))
                        }
                    }
                } else if isParsedText || !appendMixed(text, id: "b-\(id)") {
                    proseBuffer.append(.block(block))
                }

            case .codeBlock, .table, .details, .mathBlock, .horizontalRule:
                flushProse()
                segments.append(.block(block))
            }
        }
        flushProse()
        return segments
    }

    // MARK: - Deterministic Hashing

    static func computeSegmentHash(entries: [ThreadMarkdownProseEntry]) -> Int {
        var hasher = Hasher()
        hasher.combine(entries.count)
        for entry in entries {
            switch entry {
            case .syntheticParagraph(let id, let text):
                hasher.combine(0)
                hasher.combine(id)
                hasher.combine(text)
            case .block(let block):
                hasher.combine(1)
                hashBlock(block, into: &hasher)
            }
        }
        return hasher.finalize()
    }

    static func computePrecomputedDigest(
        entries: [ThreadMarkdownProseEntry],
        rustDoc: RustRichMarkdownParsedDocument?
    ) -> Int {
        guard let rustDoc else { return 0 }
        var hasher = Hasher()
        for entry in entries {
            guard case .block(let block) = entry else { continue }
            let id = block.id
            hasher.combine(id)
            if let spans = rustDoc.inlineSpansByBlockID[id] {
                hashSpans(spans, into: &hasher)
            }
            if let listSpans = rustDoc.listItemSpansByBlockID[id] {
                hasher.combine(listSpans.count)
                for spans in listSpans { hashSpans(spans, into: &hasher) }
            }
            if let markers = rustDoc.listItemMarkersByBlockID[id] {
                hasher.combine(markers)
            }
            hasher.combine(rustDoc.listItemColumnMarkersByBlockID[id])
            hasher.combine(rustDoc.inlineStylesByBlockID[id])
            hasher.combine(rustDoc.listItemStylesByBlockID[id])
            if let alert = rustDoc.blockquoteAlertByBlockID[id] {
                hasher.combine(alert.label)
            }
        }
        return hasher.finalize()
    }

    private static func hashBlock(_ block: MarkdownBlock, into hasher: inout Hasher) {
        switch block {
        case .heading(let id, let level, let text):
            hasher.combine(1); hasher.combine(id); hasher.combine(level); hasher.combine(text)
        case .paragraph(let id, let text):
            hasher.combine(2); hasher.combine(id); hasher.combine(text)
        case .bulletList(let id, let items):
            hasher.combine(3); hasher.combine(id); hasher.combine(items)
        case .nestedBulletList(let id, let items):
            hasher.combine(4); hasher.combine(id)
            for item in items { hasher.combine(item.indentLevel); hasher.combine(item.text) }
        case .orderedList(let id, let startIndex, let items):
            hasher.combine(5); hasher.combine(id); hasher.combine(startIndex); hasher.combine(items)
        case .nestedOrderedList(let id, let items):
            hasher.combine(6); hasher.combine(id)
            for item in items { hasher.combine(item.indentLevel); hasher.combine(item.number); hasher.combine(item.text) }
        case .blockquote(let id, let text):
            hasher.combine(7); hasher.combine(id); hasher.combine(text)
        case .codeBlock(let id, let language, let code):
            hasher.combine(8); hasher.combine(id); hasher.combine(language); hasher.combine(code)
        case .table(let id, let headers, let rows):
            hasher.combine(9); hasher.combine(id); hasher.combine(headers); hasher.combine(rows)
        case .details(let id, let summary, let body, let open):
            hasher.combine(10); hasher.combine(id); hasher.combine(summary); hasher.combine(body); hasher.combine(open)
        case .mathBlock(let id, let latex):
            hasher.combine(11); hasher.combine(id); hasher.combine(latex)
        case .horizontalRule(let id):
            hasher.combine(12); hasher.combine(id)
        }
    }

    private static func hashSpans(_ spans: [MarkdownInlineSpan], into hasher: inout Hasher) {
        hasher.combine(spans.count)
        for span in spans {
            switch span {
            case .text(let s): hasher.combine(1); hasher.combine(s)
            case .bold(let s): hasher.combine(2); hasher.combine(s)
            case .italic(let s): hasher.combine(3); hasher.combine(s)
            case .boldItalic(let s): hasher.combine(4); hasher.combine(s)
            case .strikethrough(let s): hasher.combine(5); hasher.combine(s)
            case .inlineCode(let s): hasher.combine(6); hasher.combine(s)
            case .inlineMath(let s): hasher.combine(7); hasher.combine(s)
            case .link(let label, let url): hasher.combine(8); hasher.combine(label); hasher.combine(url)
            case .boldLink(let label, let url): hasher.combine(9); hasher.combine(label); hasher.combine(url)
            case .threadReference(let label, let url): hasher.combine(10); hasher.combine(label); hasher.combine(url)
            }
        }
    }
}
