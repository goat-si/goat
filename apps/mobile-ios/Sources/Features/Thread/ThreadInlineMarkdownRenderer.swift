import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Builds styled SwiftUI `AttributedString` values from deterministic `InlineMarkdownParser` spans
/// with clickable links, `singleTilde: false` strikethrough, inline code wells, and neutral
/// monochrome `goat-thread://` chips (`INLINE-THREAD-REF-01`, `DESIGN.md §9`).
public enum ThreadInlineMarkdownRenderer {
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
        inlineCodeBackground: Color? = nil
    ) -> AttributedString {
        let spans = InlineMarkdownParser.parseCached(source)
        return attributedString(
            from: spans,
            palette: palette,
            baseFont: baseFont,
            baseColor: baseColor,
            inlineCodeBackground: inlineCodeBackground
        )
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

            case .link(let label, let urlString):
                var part = AttributedString(label)
                part.font = baseFont
                // A file link needs its screen; a media link needs its preview and never falls back to the file screen.
                let inertFile: Bool = if case .file(let path, let line) = ThreadFeedLink.classify(urlString) {
                    ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: canOpenFeedFile, canLoadMedia: canOpenFeedMedia) == .inert
                } else { false }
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
            return host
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
    @Environment(\.openURL) private var parentOpenURL
    @State private var mediaPreview: ThreadMediaItem?
    let source: String
    let baseFont: Font
    let baseColor: Color
    let lineSpacing: CGFloat
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    private var resolvedInlineCodeBackground: Color {
        insideBorderedSurface
            ? ThreadRNFeedStyle.userBubbleInlineCodeBg(for: palette).color
            : ThreadRNFeedStyle.mdCodeBg(for: palette).color
    }

    var body: some View {
        content.threadMediaViewer(
            isPresented: Binding(get: { mediaPreview != nil }, set: { if !$0 { mediaPreview = nil } }),
            items: mediaPreview.map { [$0] } ?? [], index: 0,
            loader: ThreadMediaLoader(loadWorkspace: workspaceMediaLoader)
        )
    }

    @ViewBuilder
    private var content: some View {
        let spans = InlineMarkdownParser.parseCached(source)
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
                            let resolution = ThreadInlineMarkdownRenderer.resolveOpenURL(
                                targetURL,
                                handler: activeThreadHandler
                            )
                            if case .fallbackToSystemURL(let fallback) = resolution {
                                parentOpenURL(fallback)
                            }
                        }
                    }
                }
            }
        } else if spans.contains(where: { if case .threadReference = $0 { return true } else { return false } }) {
            // Mixed prose + inline thread ref: single inline flowing Text with monochrome text.bubble icon (zero duplication)
            buildInlineTextWithThreadIcons(from: spans)
                .lineSpacing(lineSpacing)
                .textSelection(.enabled)
                .environment(\.openURL, OpenURLAction { url in
                    handleOpenURL(url)
                })
        } else {
            Text(
                ThreadInlineMarkdownRenderer.attributedString(
                    from: spans,
                    palette: palette,
                    baseFont: baseFont,
                    baseColor: baseColor,
                    inlineCodeBackground: resolvedInlineCodeBackground,
                    canOpenFeedFile: openFeedFile != nil,
                    canOpenFeedMedia: workspaceMediaLoader != nil
                )
            )
            .lineSpacing(lineSpacing)
            .textSelection(.enabled)
            .environment(\.openURL, OpenURLAction { url in
                handleOpenURL(url)
            })
        }
    }

    private var activeThreadHandler: ((String) -> Void)? {
        onOpenThreadReference ?? envOpenThreadReference
    }

    private func handleOpenURL(_ url: URL) -> OpenURLAction.Result {
        if case .file(let path, let line) = ThreadFeedLink.classify(url.absoluteString) {
            // RN opens media in its preview and only plain files in the file screen (thread-feed/useThreadFeedMarkdown.tsx:196-260).
            switch ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: openFeedFile != nil, canLoadMedia: workspaceMediaLoader != nil) {
            case .media(let kind):
                mediaPreview = ThreadMediaItem(id: 0, title: (path as NSString).lastPathComponent, source: .workspace(path: path), kind: kind)
                return .handled
            case .file(let path, let line):
                openFeedFile?(path, line)
                return .handled
            case .inert:
                return .discarded
            }
        }
        switch ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: activeThreadHandler) {
        case .handledInternally:
            return .handled
        case .fallbackToSystemURL:
            return .systemAction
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
