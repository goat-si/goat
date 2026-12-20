import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Bounded thread-safe LRU cache for styled `AttributedString` values built from inline markdown
/// so 120Hz scrolling never rebuilds identical styled prose on the main thread.
private final class AttributedMarkdownLRUCache: @unchecked Sendable {
    struct Key: Hashable {
        let source: String
        let foreground: GoatHexColor
        let foregroundMuted: GoatHexColor
        let focus: GoatHexColor
        let groupedCard: GoatHexColor
        let mdCodeBg: GoatHexColor
        let fontKey: String
        let baseColorKey: String
        let codeBgKey: String
        let canOpenFeedFile: Bool
        let canOpenFeedMedia: Bool
    }

    private let lock = NSLock()
    private let capacity: Int
    private var storage: [Key: (value: AttributedString, stamp: UInt64)] = [:]
    private var accessClock: UInt64 = 0
    private var hits = 0
    private var misses = 0

    init(capacity: Int = 256) {
        self.capacity = max(32, capacity)
    }

    func get(_ key: Key) -> AttributedString? {
        lock.withLock {
            guard let entry = storage[key] else {
                misses += 1
                return nil
            }
            hits += 1
            accessClock &+= 1
            storage[key] = (value: entry.value, stamp: accessClock)
            return entry.value
        }
    }

    func set(_ key: Key, value: AttributedString) {
        lock.withLock {
            accessClock &+= 1
            storage[key] = (value: value, stamp: accessClock)
            if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
                storage.removeValue(forKey: evicted)
            }
        }
    }

    func stats() -> (hits: Int, misses: Int, count: Int) {
        lock.withLock { (hits, misses, storage.count) }
    }

    func reset() {
        lock.withLock {
            storage.removeAll()
            accessClock = 0
            hits = 0
            misses = 0
        }
    }

    func trimMemory() {
        lock.withLock {
            storage.removeAll()
        }
    }
}

/// Builds styled SwiftUI `AttributedString` values from deterministic `InlineMarkdownParser` spans
/// with clickable links, `singleTilde: false` strikethrough, inline code wells, and neutral
/// monochrome `goat-thread://` chips (`INLINE-THREAD-REF-01`, `DESIGN.md §9`).
public enum ThreadInlineMarkdownRenderer {
    private static let attributedCache = AttributedMarkdownLRUCache(capacity: 256)

    internal static func attributedCacheStats() -> (hits: Int, misses: Int, count: Int) {
        attributedCache.stats()
    }

    internal static func resetAttributedCacheForTesting() {
        attributedCache.reset()
    }

    public static func trimMemory() {
        attributedCache.trimMemory()
        RustRichMarkdownBridge.trimMemory()
    }

    /// Posted when a `goat-thread://` reference is tapped without an explicit SwiftUI closure,
    /// allowing host shells to observe internal navigation while also falling back to system URL handling.
    public static let didRequestOpenThreadReferenceNotification = Notification.Name(
        "GoatMobileiOS.didRequestOpenThreadReference"
    )

    public static func attributedString(
        for source: String,
        palette: GoatColorPalette,
        baseFont: Font = ThreadRNFeedStyle.bodyFont,
        baseColor: Color? = nil,
        inlineCodeBackground: Color? = nil,
        canOpenFeedFile: Bool = true,
        canOpenFeedMedia: Bool = false
    ) -> AttributedString {
        let key = AttributedMarkdownLRUCache.Key(
            source: source,
            foreground: palette.foreground,
            foregroundMuted: palette.foregroundMuted,
            focus: palette.focus,
            groupedCard: palette.groupedCard,
            mdCodeBg: ThreadRNFeedStyle.mdCodeBg(for: palette),
            fontKey: baseFont == ThreadRNFeedStyle.bodyFont ? "body" : String(describing: baseFont),
            baseColorKey: baseColor.map { String(describing: $0) } ?? "default",
            codeBgKey: inlineCodeBackground.map { String(describing: $0) } ?? "default",
            canOpenFeedFile: canOpenFeedFile,
            canOpenFeedMedia: canOpenFeedMedia
        )
        if let cached = attributedCache.get(key) {
            return cached
        }
        let spans = RustRichMarkdownBridge.parseInlineSpansCached(source)
        let built = attributedString(
            from: spans,
            palette: palette,
            baseFont: baseFont,
            baseColor: baseColor,
            inlineCodeBackground: inlineCodeBackground,
            canOpenFeedFile: canOpenFeedFile,
            canOpenFeedMedia: canOpenFeedMedia
        )
        attributedCache.set(key, value: built)
        return built
    }

    /// Builds `AttributedString` directly from already-parsed spans so views never parse a block more than once.
    public static func attributedString(
        from spans: [MarkdownInlineSpan],
        palette: GoatColorPalette,
        baseFont: Font = ThreadRNFeedStyle.bodyFont,
        baseColor: Color? = nil,
        inlineCodeBackground: Color? = nil,
        canOpenFeedFile: Bool = true,
        canOpenFeedMedia: Bool = false
    ) -> AttributedString {
        let resolvedBaseColor = baseColor ?? palette.foreground.color
        let resolvedCodeBg = inlineCodeBackground ?? ThreadRNFeedStyle.mdCodeBg(for: palette).color
        var result = AttributedString()

        for span in spans {
            switch span {
            case .text(let value):
                var part = AttributedString(value)
                part.font = baseFont
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .bold(let value):
                var part = AttributedString(value)
                part.font = baseFont.weight(.semibold)
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .italic(let value):
                var part = AttributedString(value)
                part.font = baseFont.italic()
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .boldItalic(let value):
                var part = AttributedString(value)
                part.font = baseFont.weight(.semibold).italic()
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .strikethrough(let value):
                var part = AttributedString(value)
                part.font = baseFont
                part.foregroundColor = palette.foregroundMuted.color
                part.strikethroughStyle = .single
                result.append(part)

            case .inlineCode(let value):
                var part = AttributedString(value)
                part.font = ThreadRNFeedStyle.inlineCodeFont
                part.foregroundColor = palette.foreground.color
                part.backgroundColor = resolvedCodeBg
                result.append(part)

            case .inlineMath(let value):
                var part = AttributedString("\u{00A0}\(value)\u{00A0}")
                part.font = ThreadRNFeedStyle.inlineCodeFont
                part.foregroundColor = palette.foreground.color
                part.backgroundColor = resolvedCodeBg
                result.append(part)

            case .link(let label, let urlString), .boldLink(let label, let urlString):
                let isBoldLink: Bool = if case .boldLink = span { true } else { false }
                var part = AttributedString(label)
                part.font = isBoldLink ? baseFont.weight(.semibold) : baseFont
                // A file link needs its screen; a media link needs its preview and never falls back to the file screen or the
                // browser.
                let inertFile: Bool = switch ThreadFeedLink.classify(urlString) {
                case .file(let path, let line):
                    ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: canOpenFeedFile, canLoadMedia: canOpenFeedMedia) == .inert
                case .web(let url): ThreadFeedLinkTarget.web(url) == .inert
                case .unsupported: false
                }
                part.foregroundColor = inertFile ? resolvedBaseColor : palette.focus.color
                if !inertFile { part.underlineStyle = .single }
                if !inertFile, let url = URL(string: urlString) {
                    part.link = url
                }
                result.append(part)

            case .threadReference(let label, let urlString):
                // INLINE-THREAD-REF-01: Neutral monochrome inline chip (never blue underlined link)
                var part = AttributedString("\u{00A0}\(label)\u{00A0}")
                part.font = GoatTokens.Typography.pill
                part.foregroundColor = palette.foreground.color
                part.backgroundColor = palette.groupedCard.color
                if let url = URL(string: urlString) {
                    part.link = url
                }
                result.append(part)
            }
        }

        return result
    }

    /// Extracts a target thread identifier from an internal `goat-thread://` URL
    /// (e.g. `goat-thread://v1/thr_abc` -> `"thr_abc"`, `goat-thread://thr_abc` -> `"thr_abc"`).
    public static func extractThreadID(from url: URL) -> String? {
        guard url.scheme?.lowercased() == "goat-thread" else { return nil }
        let components = url.pathComponents.filter { $0 != "/" && !$0.isEmpty }
        if let last = components.last {
            return last
        }
        if let host = url.host, !host.isEmpty, host != "v1" {
            return host.removingPercentEncoding ?? host
        }
        return nil
    }

    /// Resolves URL dispatch without silently swallowing taps when no internal handler is injected.
    public static func resolveOpenURL(
        _ url: URL,
        handler: ((String) -> Void)?
    ) -> ThreadOpenURLResolution {
        guard let scheme = url.scheme?.lowercased() else {
            return .discarded
        }
        if scheme == "goat-thread" {
            guard let threadID = extractThreadID(from: url) else {
                return .discarded
            }
            if let handler {
                handler(threadID)
                return .handledInternally(threadID: threadID)
            }
            NotificationCenter.default.post(
                name: didRequestOpenThreadReferenceNotification,
                object: nil,
                userInfo: ["threadID": threadID, "url": url]
            )
            return .fallbackToSystemURL(url)
        }
        if scheme == "http" || scheme == "https" || scheme == "mailto" {
            return .fallbackToSystemURL(url)
        }
        return .discarded
    }

    /// RN-exact heading font size scale `[21, 19, 17, 15, 15, 15]pt` (`FeedTheme.swift`, `RN-Parity-Spec-2` §1.4).
    public static func headingFontSize(for level: Int) -> CGFloat {
        let index = max(0, min(ThreadRNFeedStyle.headingFontSizes.count - 1, level - 1))
        return ThreadRNFeedStyle.headingFontSizes[index]
    }

    /// Stepped RN-exact heading font scale `[21, 19, 17, 15, 15, 15]pt` bold above `16pt` body prose (`>= 12pt` hard floor `INV-07`).
    public static func headingFont(for level: Int) -> Font {
        Font.system(size: headingFontSize(for: level), weight: .bold, design: .default)
    }
}

/// Neutral monochrome `6pt` rounded inline thread reference chip with `text.bubble` icon
/// (`DESIGN.md §9 INLINE-THREAD-REF-01`, `FE-COLOR-RESTRAINT-01`).
public struct ThreadReferenceChipView: View {
    @Environment(\.goatPalette) private var palette
    public let label: String
    public let threadID: String
    public let url: URL?
    public let insideBorderedSurface: Bool
    public let onTap: (String, URL?) -> Void

    public init(
        label: String,
        threadID: String,
        url: URL? = nil,
        insideBorderedSurface: Bool = false,
        onTap: @escaping (String, URL?) -> Void
    ) {
        self.label = label
        self.threadID = threadID
        self.url = url
        self.insideBorderedSurface = insideBorderedSurface
        self.onTap = onTap
    }

    public var body: some View {
        Button {
            onTap(threadID, url)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "text.bubble")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                Text(label)
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(insideBorderedSurface ? palette.card.color : palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .strokeBorder(
                        insideBorderedSurface ? Color.clear : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open referenced thread \(label)")
    }
}

/// Renders inline markdown prose parsing `source` ONCE per render (via `InlineMarkdownParser.parseCached`).
/// - Standalone thread references render once as rounded monochrome `ThreadReferenceChipView` pills.
/// - Mixed prose with inline thread references renders once inline with a monochrome `text.bubble` icon
///   and monochrome chip tint (zero duplicate chip strip below) while routing `goat-thread://` taps
///   through internal handler or notification + system URL fallback (never a silent no-op).
struct ThreadInlineProseView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatOpenThreadReference) private var envOpenThreadReference
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.threadWorkspaceMediaLoader) private var workspaceMediaLoader
    @Environment(\.threadWorkspaceRoot) private var workspaceRoot
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Environment(\.openURL) private var parentOpenURL
    @State private var mediaPreview: ThreadMediaItem?
    let source: String
    let precomputedSpans: [MarkdownInlineSpan]?
    let baseFont: Font
    let baseColor: Color
    let lineSpacing: CGFloat
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    init(
        source: String,
        precomputedSpans: [MarkdownInlineSpan]? = nil,
        baseFont: Font,
        baseColor: Color,
        lineSpacing: CGFloat,
        insideBorderedSurface: Bool,
        onOpenThreadReference: ((String) -> Void)?
    ) {
        self.source = source
        self.precomputedSpans = precomputedSpans
        self.baseFont = baseFont
        self.baseColor = baseColor
        self.lineSpacing = lineSpacing
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
    }

    private var resolvedInlineCodeBackground: Color {
        insideBorderedSurface
            ? ThreadRNFeedStyle.userBubbleInlineCodeBg(for: palette).color
            : ThreadRNFeedStyle.mdCodeBg(for: palette).color
    }

    var body: some View {
        content.modifier(ThreadProseMediaPreview(item: $mediaPreview, loadWorkspace: workspaceMediaLoader))
    }

    @ViewBuilder
    private var content: some View {
        let spans = precomputedSpans ?? RustRichMarkdownBridge.parseInlineSpansCached(source)
        let standaloneRefs = extractStandaloneThreadRefs(from: spans)

        if let standaloneRefs {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(Array(standaloneRefs.enumerated()), id: \.offset) { _, ref in
                        ThreadReferenceChipView(
                            label: ref.label,
                            threadID: ref.threadID,
                            url: ref.url,
                            insideBorderedSurface: insideBorderedSurface
                        ) { _, refURL in
                            guard let targetURL = refURL ?? URL(string: "goat-thread://v1/\(ref.threadID)") else { return }
                            openThread(targetURL)
                        }
                        .threadFeedLinkMenus(
                            (ref.url ?? URL(string: "goat-thread://v1/\(ref.threadID)")).flatMap {
                                ThreadFeedLinkMenu.menu(href: $0.absoluteString, label: ref.label, workspaceRoot: workspaceRoot, canOpenFile: openFeedFile != nil, canLoadMedia: workspaceMediaLoader != nil)
                            }.map { [$0] } ?? [],
                            perform: performLinkAction
                        )
                    }
                }
            }
        } else if let selectable = selectableProse(spans) {
            selectable
        } else if spans.contains(where: { if case .threadReference = $0 { return true } else { return false } }) {
            // Mixed prose + inline thread ref: single inline flowing Text with monochrome text.bubble icon (zero duplication)
            buildInlineTextWithThreadIcons(from: spans)
                .lineSpacing(lineSpacing)
                .textSelection(.enabled)
                .environment(\.openURL, OpenURLAction { url in
                    handleOpenURL(url)
                })
                .threadFeedLinkMenus(linkMenus(spans), perform: performLinkAction)
        } else {
            let attributed: AttributedString = if let precomputedSpans {
                ThreadInlineMarkdownRenderer.attributedString(
                    from: precomputedSpans,
                    palette: palette,
                    baseFont: baseFont,
                    baseColor: baseColor,
                    inlineCodeBackground: resolvedInlineCodeBackground,
                    canOpenFeedFile: openFeedFile != nil,
                    canOpenFeedMedia: workspaceMediaLoader != nil
                )
            } else {
                ThreadInlineMarkdownRenderer.attributedString(
                    for: source,
                    palette: palette,
                    baseFont: baseFont,
                    baseColor: baseColor,
                    inlineCodeBackground: resolvedInlineCodeBackground,
                    canOpenFeedFile: openFeedFile != nil,
                    canOpenFeedMedia: workspaceMediaLoader != nil
                )
            }
            Text(attributed)
            .lineSpacing(lineSpacing)
            .textSelection(.enabled)
            .environment(\.openURL, OpenURLAction { url in
                handleOpenURL(url)
            })
            .threadFeedLinkMenus(linkMenus(spans), perform: performLinkAction)
        }
    }

    private func linkMenus(_ spans: [MarkdownInlineSpan]) -> [ThreadFeedLinkMenu] {
        ThreadFeedLinkMenu.menus(in: spans, workspaceRoot: workspaceRoot, canOpenFile: openFeedFile != nil, canLoadMedia: workspaceMediaLoader != nil)
    }

    /// A body paragraph or heading with link menus draws in a text view that keeps selection and gives each link its own
    /// menu, as RN's `SelectableMarkdownText` does (P8A2-03, P9O2-06). Other fonts, static renders and macOS keep SwiftUI text.
    private func selectableProse(_ spans: [MarkdownInlineSpan]) -> AnyView? {
        #if canImport(UIKit)
        guard !staticRendering, let font = ThreadInlineMarkdownRenderer.selectableFontSpec(for: baseFont) else { return nil }
        let menus = linkMenus(spans)
        guard !menus.isEmpty else { return nil }
        let menuLinks = Set(menus.map { ThreadFeedLinkMenu.lookupKey($0.id) })
        let text = ThreadInlineMarkdownRenderer.uiAttributedString(
            from: spans, font: font, menuLinks: menuLinks, palette: palette, baseColor: baseColor,
            inlineCodeBackground: resolvedInlineCodeBackground,
            chipBackground: insideBorderedSurface ? palette.card.color : palette.groupedCard.color, lineSpacing: lineSpacing,
            canOpenFeedFile: openFeedFile != nil, canOpenFeedMedia: workspaceMediaLoader != nil
        )
        let menuOnlyLinks = Set(menus.filter {
            ThreadInlineMarkdownRenderer.selectableLinkStyle(
                href: $0.id, hasMenu: true, canOpenFeedFile: openFeedFile != nil, canOpenFeedMedia: workspaceMediaLoader != nil
            ) == .menuOnly
        }.map { ThreadFeedLinkMenu.lookupKey($0.id) })
        return AnyView(ThreadSelectableProseText(
            text: text,
            menus: Dictionary(menus.map { (ThreadFeedLinkMenu.lookupKey($0.id), $0) }, uniquingKeysWith: { first, _ in first }),
            menuOnlyLinks: menuOnlyLinks,
            open: { url in openFromTextView(url) },
            perform: performLinkAction
        ))
        #else
        return nil
        #endif
    }

    /// RN's link menu actions (useThreadFeedMarkdown.tsx:326-380): open the thread or file as a tap does, or copy.
    private func performLinkAction(_ action: ThreadFeedLinkMenu.Action) {
        switch action {
        case .openThread(let url): openThread(url)
        case .copyLink(let text), .copyFullPath(let text), .copyRelativePath(let text):
            ThreadFeedClipboard.copy(text)
            haptics?.selectionTick()
        case .open(let href): if let url = URL(string: href) { _ = handleOpenURL(url) }
        }
    }

    private func openThread(_ url: URL) {
        if case .fallbackToSystemURL(let fallback) = ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: activeThreadHandler) {
            parentOpenURL(fallback)
        }
    }

    private var activeThreadHandler: ((String) -> Void)? {
        onOpenThreadReference ?? envOpenThreadReference
    }

    private enum LinkRoute { case handled, discarded, system }

    private func handleOpenURL(_ url: URL) -> OpenURLAction.Result {
        switch routeLink(url) {
        case .handled: .handled
        case .discarded: .discarded
        case .system: .systemAction
        }
    }

    /// A link opened from the selectable text view: the feed's own destinations first, then the system for web pages.
    private func openFromTextView(_ url: URL) {
        if case .system = routeLink(url) { parentOpenURL(url) }
    }

    private func routeLink(_ url: URL) -> LinkRoute {
        if case .file(let path, let line) = ThreadFeedLink.classify(url.absoluteString) {
            // RN opens media in its preview and only plain files in the file screen (thread-feed/useThreadFeedMarkdown.tsx:196-260).
            switch ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: openFeedFile != nil, canLoadMedia: workspaceMediaLoader != nil) {
            case .media(let kind):
                mediaPreview = ThreadMediaItem(id: 0, title: (path as NSString).lastPathComponent, source: .workspace(path: path), kind: kind)
                return .handled
            case .file(let path, let line):
                openFeedFile?(path, line)
                return .handled
            case .inert, .link:
                return .discarded
            }
        }
        // RN previews direct media URLs in the app (lib/markdownMedia.ts:58-120): the viewer's kinds open it, the others stay
        // in the app; other web links open as links.
        if case .web(let webURL) = ThreadFeedLink.classify(url.absoluteString) {
            switch ThreadFeedLinkTarget.web(webURL) {
            case .media:
                if let preview = ThreadMediaItem.webPreview(for: webURL) { mediaPreview = preview }
                return .handled
            case .inert:
                return .discarded
            case .file, .link:
                break
            }
        }
        switch ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: activeThreadHandler) {
        case .handledInternally:
            return .handled
        case .fallbackToSystemURL:
            return .system
        case .discarded:
            return .discarded
        }
    }

    private func extractStandaloneThreadRefs(
        from spans: [MarkdownInlineSpan]
    ) -> [(label: String, threadID: String, url: URL?)]? {
        guard !spans.isEmpty else { return nil }
        var refs: [(label: String, threadID: String, url: URL?)] = []
        for span in spans {
            switch span {
            case .threadReference(let label, let urlString):
                let url = URL(string: urlString)
                let tid = url.flatMap { ThreadInlineMarkdownRenderer.extractThreadID(from: $0) } ?? label
                refs.append((label, tid, url))
            case .text(let s) where s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty:
                continue
            default:
                return nil
            }
        }
        return refs.isEmpty ? nil : refs
    }

    private func buildInlineTextWithThreadIcons(from spans: [MarkdownInlineSpan]) -> Text {
        var combined = Text("")
        var buffer: [MarkdownInlineSpan] = []

        func flushBuffer() {
            guard !buffer.isEmpty else { return }
            let attr = ThreadInlineMarkdownRenderer.attributedString(
                from: buffer,
                palette: palette,
                baseFont: baseFont,
                baseColor: baseColor,
                inlineCodeBackground: resolvedInlineCodeBackground,
                canOpenFeedFile: openFeedFile != nil,
                canOpenFeedMedia: workspaceMediaLoader != nil
            )
            combined = combined + Text(attr)
            buffer.removeAll(keepingCapacity: true)
        }

        for span in spans {
            if case .threadReference(let label, let urlString) = span {
                flushBuffer()
                let iconText = Text(Image(systemName: "text.bubble"))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                var labelAttr = AttributedString("\u{00A0}\(label)\u{00A0}")
                labelAttr.font = GoatTokens.Typography.pill
                labelAttr.foregroundColor = palette.foreground.color
                labelAttr.backgroundColor = insideBorderedSurface ? palette.card.color : palette.groupedCard.color
                if let url = URL(string: urlString) {
                    labelAttr.link = url
                }
                combined = combined + iconText + Text(labelAttr)
            } else {
                buffer.append(span)
            }
        }
        flushBuffer()
        return combined
    }
}

/// The media viewer a prose link opens. The loader lives in `@StateObject`, so a re-render of the row (a streamed token, a
/// new message) keeps the open viewer's loads instead of starting a fresh loader under it (P7C-04).
private struct ThreadProseMediaPreview: ViewModifier {
    @Binding var item: ThreadMediaItem?
    @StateObject private var loader: ThreadMediaLoader

    init(item: Binding<ThreadMediaItem?>, loadWorkspace: (@MainActor @Sendable (String) async throws -> URL)?) {
        self._item = item
        self._loader = StateObject(wrappedValue: ThreadMediaLoader(loadWorkspace: loadWorkspace))
    }

    func body(content: Content) -> some View {
        content.threadMediaViewer(
            isPresented: Binding(get: { item != nil }, set: { if !$0 { item = nil } }),
            items: item.map { [$0] } ?? [], index: 0, loader: loader
        )
    }
}
