import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Pure width-constrained intrinsic sizing policy for `SelectableMarkdownTextView`.
/// Ensures strictly positive SwiftUI layout flexibility (`minWidth < maxWidth`) so `HStack`/`VStack`
/// NEVER crush prose to 50% width, while allowing assistant prose to span 100% of viewport width
/// and user message bubbles (`shrinkWrapsWidth: true`) to hug short messages without clipping.
enum SelectableMarkdownSizing {
    static let maxMeasureWidth: CGFloat = 4_096

    static func resolveSize(
        proposal: ProposedViewSize,
        fallbackWidth: CGFloat = 390,
        shrinkWrapsWidth: Bool,
        measure: (CGFloat) -> CGSize
    ) -> CGSize {
        let safeFallback = (fallbackWidth.isFinite && fallbackWidth > 0)
            ? min(maxMeasureWidth, max(1, fallbackWidth))
            : 390

        guard let proposedWidth = proposal.width, !proposedWidth.isNaN else {
            let fit = measure(safeFallback)
            let width = min(safeFallback, max(1, finiteCeil(fit.width)))
            return CGSize(width: width, height: finiteCeil(fit.height))
        }

        if proposedWidth <= 0 {
            let fit = measure(safeFallback)
            return CGSize(width: 1, height: finiteCeil(fit.height))
        }

        if !proposedWidth.isFinite {
            let fit = measure(maxMeasureWidth)
            let width = min(maxMeasureWidth, max(1, finiteCeil(fit.width)))
            return CGSize(width: width, height: finiteCeil(fit.height))
        }

        let targetWidth = min(maxMeasureWidth, max(1, proposedWidth))
        let fit = measure(targetWidth)
        let baseHeight = finiteCeil(fit.height)

        if shrinkWrapsWidth {
            let naturalWidth = finiteCeil(fit.width)
            let paddedWidth = min(targetWidth, max(1, naturalWidth + 1))
            if paddedWidth < targetWidth {
                let remeasured = measure(paddedWidth)
                return CGSize(width: paddedWidth, height: max(baseHeight, finiteCeil(remeasured.height)))
            }
            return CGSize(width: targetWidth, height: baseHeight)
        }

        return CGSize(width: targetWidth, height: baseHeight)
    }

    static func widthBucket(
        proposal: ProposedViewSize,
        fallbackWidth: CGFloat = 390
    ) -> (bucket: Int, finiteTargetWidth: CGFloat?) {
        let safeFallback = (fallbackWidth.isFinite && fallbackWidth > 0)
            ? min(maxMeasureWidth, max(1, fallbackWidth))
            : 390
        let fallbackQuarterPt = max(1, Int((safeFallback * 4).rounded()))
        guard let proposedWidth = proposal.width, !proposedWidth.isNaN else {
            return (-fallbackQuarterPt, nil)
        }
        if proposedWidth <= 0 {
            return (-10_000_000 - fallbackQuarterPt, nil)
        }
        if !proposedWidth.isFinite {
            return (Int.max, nil)
        }
        let targetWidth = min(maxMeasureWidth, max(1, proposedWidth))
        let bucket = max(1, Int((targetWidth * 4).rounded()))
        return (bucket, targetWidth)
    }

    @MainActor
    static func resolveSizeCached(
        cacheKey: ThreadMarkdownProseCacheKey,
        proposal: ProposedViewSize,
        fallbackWidth: CGFloat = 390,
        shrinkWrapsWidth: Bool,
        cache: SelectableMarkdownSizeCache = .shared,
        measure: (CGFloat) -> CGSize
    ) -> CGSize {
        let (bucket, finiteTargetWidth) = widthBucket(proposal: proposal, fallbackWidth: fallbackWidth)
        let key = SelectableMarkdownSizeCacheKey(
            proseCacheKey: cacheKey,
            widthBucket: bucket,
            shrinkWrapsWidth: shrinkWrapsWidth
        )
        if let cached = cache.get(key) {
            if let targetWidth = finiteTargetWidth {
                let resolvedWidth = shrinkWrapsWidth ? min(targetWidth, cached.width) : targetWidth
                return CGSize(width: resolvedWidth, height: cached.height)
            }
            return cached
        }
        let computed = resolveSize(
            proposal: proposal,
            fallbackWidth: fallbackWidth,
            shrinkWrapsWidth: shrinkWrapsWidth,
            measure: measure
        )
        cache.set(key, value: computed)
        return computed
    }

    private static func finiteCeil(_ value: CGFloat) -> CGFloat {
        (value.isFinite && value >= 0) ? ceil(value) : 0
    }
}

#if canImport(UIKit)
/// Lightweight `UITextView` subclass that draws RN 1:1 rounded surface + 1pt hairline borders
/// behind contiguous `.goatBlockquoteSurface` attributed ranges without breaking continuous
/// cross-block text selection.
final class GoatSelectableProseUITextView: UITextView {
    var quoteFillColor: UIColor = .clear
    var quoteBorderColor: UIColor = .clear

    override func draw(_ rect: CGRect) {
        drawBlockquoteSurfaces()
        super.draw(rect)
    }

    private func drawBlockquoteSurfaces() {
        guard let attributed = attributedText, attributed.length > 0 else { return }
        let fullRange = NSRange(location: 0, length: attributed.length)
        var quoteRanges: [NSRange] = []
        attributed.enumerateAttribute(.goatBlockquoteSurface, in: fullRange, options: []) { value, range, _ in
            guard (value as? Bool) == true else { return }
            if let last = quoteRanges.last, last.location + last.length == range.location {
                quoteRanges[quoteRanges.count - 1] = NSRange(location: last.location, length: last.length + range.length)
            } else {
                quoteRanges.append(range)
            }
        }
        guard !quoteRanges.isEmpty else { return }

        let cornerRadius = ThreadRNFeedStyle.blockquoteCornerRadius
        let verticalPad: CGFloat = 6

        for nsRange in quoteRanges {
            guard let textBounds = boundingVerticalSpan(for: nsRange) else { continue }
            let topY = max(0.5, floor(textBounds.minY - verticalPad))
            let bottomY = min(bounds.height - 0.5, ceil(textBounds.maxY + verticalPad))
            let boxRect = CGRect(
                x: 0.5,
                y: topY,
                width: max(0, bounds.width - 1),
                height: max(0, bottomY - topY)
            )
            guard boxRect.width > 2, boxRect.height > 2 else { continue }
            let path = UIBezierPath(roundedRect: boxRect, cornerRadius: cornerRadius)
            quoteFillColor.setFill()
            path.fill()
            if quoteBorderColor.cgColor.alpha > 0.001 {
                quoteBorderColor.setStroke()
                path.lineWidth = ThreadRNFeedStyle.blockquoteBorderWidth
                path.stroke()
            }
        }
    }

    private func boundingVerticalSpan(for nsRange: NSRange) -> CGRect? {
        guard let textLayoutManager = textLayoutManager,
              let contentManager = textLayoutManager.textContentManager,
              let start = contentManager.location(contentManager.documentRange.location, offsetBy: nsRange.location),
              let end = contentManager.location(start, offsetBy: nsRange.length),
              let textRange = NSTextRange(location: start, end: end)
        else {
            return nil
        }
        textLayoutManager.ensureLayout(for: textRange)
        var unionRect = CGRect.null
        _ = textLayoutManager.enumerateTextLayoutFragments(from: start, options: [.ensuresLayout]) { fragment in
            if fragment.rangeInElement.location.compare(end) != .orderedAscending { return false }
            let frame = fragment.layoutFragmentFrame
            if fragment.textLineFragments.isEmpty {
                if frame.height > 0 {
                    unionRect = unionRect.isNull ? frame : unionRect.union(frame)
                }
            } else {
                for line in fragment.textLineFragments {
                    let lineRect = line.typographicBounds.offsetBy(dx: frame.minX, dy: frame.minY)
                    if lineRect.height > 0 {
                        unionRect = unionRect.isNull ? lineRect : unionRect.union(lineRect)
                    }
                }
            }
            return true
        }
        return unionRect.isNull ? nil : unionRect
    }
}

/// Unified full-width `UITextView` wrapper rendering one contiguous markdown prose segment
/// (headings, paragraphs, bullet/ordered/nested lists, blockquotes) so iOS blue text-selection
/// handles drag continuously across bullets and paragraphs without stopping, while keeping
/// link taps (`goat-thread://`, files, web) and per-link long-press menus intact.
struct SelectableMarkdownTextView: UIViewRepresentable {
    let result: ThreadMarkdownProseRenderResult
    let quoteFillColor: UIColor
    let quoteBorderColor: UIColor
    let shrinkWrapsWidth: Bool
    let onOpenURL: (URL) -> Void
    let onPerformMenuAction: (ThreadFeedLinkMenu.Action) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    private static func makeConfiguredTextView() -> GoatSelectableProseUITextView {
        let view = GoatSelectableProseUITextView()
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.contentMode = .redraw
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.textContainer.maximumNumberOfLines = 0
        view.textContainer.lineBreakMode = .byWordWrapping
        view.textContainer.widthTracksTextView = true
        view.linkTextAttributes = [:]
        view.dataDetectorTypes = []
        view.showsVerticalScrollIndicator = false
        view.showsHorizontalScrollIndicator = false
        view.adjustsFontForContentSizeCategory = false
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.setContentHuggingPriority(.required, for: .vertical)
        return view
    }

    func makeUIView(context: Context) -> GoatSelectableProseUITextView {
        let view = GoatSelectableProseUITextViewPool.shared.dequeueOrCreate {
            Self.makeConfiguredTextView()
        }
        view.delegate = context.coordinator
        return view
    }

    static func dismantleUIView(_ uiView: GoatSelectableProseUITextView, coordinator: Coordinator) {
        resetForReuse(uiView, coordinator: coordinator)
        // Defer pooling to the next main-runloop turn so an outgoing LazyVStack PlatformViewHost
        // finishes detaching `uiView` before another row can dequeue and reparent it (C-Gate P1-2).
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                guard uiView.superview == nil else { return }
                GoatSelectableProseUITextViewPool.shared.recycle(uiView)
            }
        }
    }

    static func resetForReuse(_ uiView: GoatSelectableProseUITextView, coordinator: Coordinator) {
        if uiView.isFirstResponder {
            uiView.resignFirstResponder()
        }
        uiView.delegate = nil
        uiView.selectedTextRange = nil
        uiView.attributedText = nil
        uiView.quoteFillColor = .clear
        uiView.quoteBorderColor = .clear
        uiView.contentOffset = .zero
        // Resetting frame to .zero forces SwiftUI placement to transition bounds.size on reuse
        // so UIKit's `widthTracksTextView` always syncs `textContainer.size.width` (C-Gate P1-1).
        uiView.frame = .zero
        uiView.textContainer.size = CGSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        uiView.invalidateIntrinsicContentSize()
        uiView.setNeedsLayout()
        coordinator.lastAppliedCacheKey = nil
        coordinator.menusByKey = [:]
        coordinator.menuOnlyLinks = []
        coordinator.onOpenURL = { _ in }
        coordinator.onPerformMenuAction = { _ in }
    }

    func updateUIView(_ view: GoatSelectableProseUITextView, context: Context) {
        context.coordinator.menusByKey = result.menusByKey
        context.coordinator.menuOnlyLinks = result.menuOnlyLinks
        context.coordinator.onOpenURL = onOpenURL
        context.coordinator.onPerformMenuAction = onPerformMenuAction

        if view.quoteFillColor != quoteFillColor || view.quoteBorderColor != quoteBorderColor {
            view.quoteFillColor = quoteFillColor
            view.quoteBorderColor = quoteBorderColor
            view.setNeedsDisplay()
        }

        // Avoid reassigning `attributedText` when the cached prose result is unchanged so active
        // iOS selection handles are never interrupted during parent SwiftUI re-renders.
        if context.coordinator.lastAppliedCacheKey != result.cacheKey {
            view.attributedText = result.attributedString
            context.coordinator.lastAppliedCacheKey = result.cacheKey
            if view.textContainer.size.width <= 0, view.bounds.width > 0 {
                view.textContainer.size = CGSize(width: view.bounds.width, height: .greatestFiniteMagnitude)
            }
            view.invalidateIntrinsicContentSize()
            view.setNeedsDisplay()
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: GoatSelectableProseUITextView, context: Context) -> CGSize? {
        let fallbackWidth = uiView.window?.windowScene?.screen.bounds.width ?? 390
        return SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: result.cacheKey,
            proposal: proposal,
            fallbackWidth: fallbackWidth,
            shrinkWrapsWidth: shrinkWrapsWidth
        ) { measureWidth in
            if context.coordinator.lastAppliedCacheKey != result.cacheKey {
                uiView.attributedText = result.attributedString
                context.coordinator.lastAppliedCacheKey = result.cacheKey
                uiView.setNeedsDisplay()
            }
            let savedSize = uiView.textContainer.size
            uiView.textContainer.size = CGSize(width: measureWidth, height: .greatestFiniteMagnitude)
            let measuredWidth: CGFloat
            var height: CGFloat
            if let textLayoutManager = uiView.textLayoutManager {
                textLayoutManager.ensureLayout(for: textLayoutManager.documentRange)
                let usage = textLayoutManager.usageBoundsForTextContainer
                let layoutHeight = ceil(usage.maxY)
                let layoutWidth = ceil(max(usage.width, usage.maxX))
                let hasValidLayout = layoutHeight.isFinite && layoutHeight > 0
                    && (!shrinkWrapsWidth || (layoutWidth.isFinite && layoutWidth > 0))
                if hasValidLayout {
                    measuredWidth = layoutWidth
                    height = layoutHeight
                } else {
                    let fit = uiView.sizeThatFits(CGSize(width: measureWidth, height: .greatestFiniteMagnitude))
                    measuredWidth = fit.width
                    height = max(fit.height, layoutHeight.isFinite ? layoutHeight : 0)
                }
            } else {
                let fit = uiView.sizeThatFits(CGSize(width: measureWidth, height: .greatestFiniteMagnitude))
                measuredWidth = fit.width
                height = fit.height
            }
            if let attr = uiView.attributedText, attr.length > 0,
               (attr.attribute(.goatBlockquoteSurface, at: attr.length - 1, effectiveRange: nil) as? Bool) == true
            {
                height += 6
            }
            // Never restore a zero container width (TextKit 2 treats width == 0 as unconstrained/unwrapped, C-Gate P1-1).
            if savedSize.width > 0 {
                uiView.textContainer.size = savedSize
            } else if uiView.bounds.width > 0 {
                uiView.textContainer.size = CGSize(width: uiView.bounds.width, height: .greatestFiniteMagnitude)
            } else {
                uiView.textContainer.size = CGSize(width: measureWidth, height: .greatestFiniteMagnitude)
            }
            return CGSize(width: measuredWidth, height: height)
        }
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var lastAppliedCacheKey: ThreadMarkdownProseCacheKey?
        var menusByKey: [String: ThreadFeedLinkMenu] = [:]
        var menuOnlyLinks: Set<String> = []
        var onOpenURL: (URL) -> Void = { _ in }
        var onPerformMenuAction: (ThreadFeedLinkMenu.Action) -> Void = { _ in }

        func textView(
            _ textView: UITextView,
            primaryActionFor textItem: UITextItem,
            defaultAction: UIAction
        ) -> UIAction? {
            guard case .link(let url) = textItem.content else { return defaultAction }
            if menuOnlyLinks.contains(url.absoluteString) { return nil }
            let open = onOpenURL
            return UIAction { _ in open(url) }
        }

        func textView(
            _ textView: UITextView,
            menuConfigurationFor textItem: UITextItem,
            defaultMenu: UIMenu
        ) -> UITextItem.MenuConfiguration? {
            guard case .link(let url) = textItem.content else { return nil }
            guard let menu = menusByKey[url.absoluteString] else {
                // Keep native iOS "Open Link / Copy Link" context menu for standard web links.
                return UITextItem.MenuConfiguration(menu: defaultMenu)
            }
            let perform = onPerformMenuAction
            let actions = menu.actions.map { action in
                UIAction(title: action.title, image: UIImage(systemName: action.systemImage)) { _ in
                    perform(action)
                }
            }
            return UITextItem.MenuConfiguration(menu: UIMenu(title: menu.title, children: actions))
        }
    }
}
#endif

/// Renders a contiguous markdown prose segment using one unified `SelectableMarkdownTextView` on
/// live iOS surfaces, and falls back to SwiftUI static text for `ImageRenderer` snapshots & macOS SPM.
struct ThreadMarkdownProseSegmentView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatOpenThreadReference) private var envOpenThreadReference
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.threadWorkspaceMediaLoader) private var workspaceMediaLoader
    @Environment(\.threadWorkspaceRoot) private var workspaceRoot
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Environment(\.openURL) private var parentOpenURL
    @State private var mediaPreview: ThreadMediaItem?

    let entries: [ThreadMarkdownProseEntry]
    let rustDoc: RustRichMarkdownParsedDocument?
    let isMutedProse: Bool
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    var body: some View {
        content.modifier(ProseSegmentMediaPreviewModifier(item: $mediaPreview, loadWorkspace: workspaceMediaLoader))
    }

    @ViewBuilder
    private var content: some View {
        #if canImport(UIKit)
        if !staticRendering {
            let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
                entries: entries,
                rustDoc: rustDoc,
                palette: palette,
                isMutedProse: isMutedProse,
                insideBorderedSurface: insideBorderedSurface,
                workspaceRoot: workspaceRoot,
                canOpenFeedFile: openFeedFile != nil,
                canOpenFeedMedia: workspaceMediaLoader != nil
            )
            let quoteFill = UIColor(
                insideBorderedSurface ? palette.card.color : ThreadRNFeedStyle.blockquoteBg(for: palette).color
            )
            let quoteBorder = insideBorderedSurface
                ? UIColor.clear
                : UIColor(ThreadRNFeedStyle.subtleBorder(for: palette).color)
            SelectableMarkdownTextView(
                result: built,
                quoteFillColor: quoteFill,
                quoteBorderColor: quoteBorder,
                shrinkWrapsWidth: insideBorderedSurface,
                onOpenURL: openFromTextView,
                onPerformMenuAction: performLinkAction
            )
        } else {
            staticFallbackBody
        }
        #else
        staticFallbackBody
        #endif
    }

    private var activeThreadHandler: ((String) -> Void)? {
        onOpenThreadReference ?? envOpenThreadReference
    }

    private func openFromTextView(_ url: URL) {
        if case .system = routeLink(url) {
            parentOpenURL(url)
        }
    }

    private func performLinkAction(_ action: ThreadFeedLinkMenu.Action) {
        switch action {
        case .openThread(let url):
            if case .fallbackToSystemURL(let fallback) = ThreadInlineMarkdownRenderer.resolveOpenURL(
                url,
                handler: activeThreadHandler
            ) {
                parentOpenURL(fallback)
            }
        case .copyLink(let text), .copyFullPath(let text), .copyRelativePath(let text):
            ThreadFeedClipboard.copy(text)
            haptics?.selectionTick()
        case .open(let href):
            if let url = URL(string: href) {
                openFromTextView(url)
            }
        }
    }

    private enum LinkRoute { case handled, discarded, system }

    private func routeLink(_ url: URL) -> LinkRoute {
        if case .file(let path, let line) = ThreadFeedLink.classify(url.absoluteString) {
            switch ThreadFeedLinkTarget.resolve(
                path: path,
                line: line,
                canOpenFile: openFeedFile != nil,
                canLoadMedia: workspaceMediaLoader != nil
            ) {
            case .media(let kind):
                mediaPreview = ThreadMediaItem(
                    id: 0,
                    title: (path as NSString).lastPathComponent,
                    source: .workspace(path: path),
                    kind: kind
                )
                return .handled
            case .file(let resolvedPath, let resolvedLine):
                openFeedFile?(resolvedPath, resolvedLine)
                return .handled
            case .inert, .link:
                return .discarded
            }
        }
        if case .web(let webURL) = ThreadFeedLink.classify(url.absoluteString) {
            switch ThreadFeedLinkTarget.web(webURL) {
            case .media:
                if let preview = ThreadMediaItem.webPreview(for: webURL) {
                    mediaPreview = preview
                }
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

    /// Clean SwiftUI fallback used by headless `ImageRenderer` snapshots and macOS SPM builds.
    @ViewBuilder
    private var staticFallbackBody: some View {
        let proseColor = isMutedProse ? palette.foregroundMuted.color : palette.foreground.color
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
                switch entry {
                case .syntheticParagraph(_, let text):
                    ThreadInlineProseView(
                        source: text,
                        baseFont: ThreadRNFeedStyle.bodyFont,
                        baseColor: proseColor,
                        lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
                    )

                case .block(let block):
                    staticFallbackBlock(block, proseColor: proseColor)
                }
            }
        }
    }

    @ViewBuilder
    private func staticFallbackBlock(_ block: MarkdownBlock, proseColor: Color) -> some View {
        switch block {
        case .heading(let id, let level, let text):
            ThreadInlineProseView(
                source: text,
                precomputedSpans: rustDoc?.inlineSpansByBlockID[id],
                baseFont: ThreadInlineMarkdownRenderer.headingFont(for: level),
                baseColor: proseColor,
                lineSpacing: 3,
                insideBorderedSurface: insideBorderedSurface,
                onOpenThreadReference: onOpenThreadReference
            )
            .padding(.top, level <= 2 ? 4 : 2)
            .accessibilityAddTraits(.isHeader)

        case .paragraph(let id, let text):
            ThreadInlineProseView(
                source: text,
                precomputedSpans: rustDoc?.inlineSpansByBlockID[id],
                baseFont: ThreadRNFeedStyle.bodyFont,
                baseColor: proseColor,
                lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                insideBorderedSurface: insideBorderedSurface,
                onOpenThreadReference: onOpenThreadReference
            )

        case .bulletList(let id, let items):
            let itemSpans = rustDoc?.listItemSpansByBlockID[id]
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                    HStack(alignment: .top, spacing: 6) {
                        Text("•")
                            .font(ThreadRNFeedStyle.bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                        ThreadInlineProseView(
                            source: item,
                            precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                            baseFont: ThreadRNFeedStyle.bodyFont,
                            baseColor: proseColor,
                            lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                            insideBorderedSurface: insideBorderedSurface,
                            onOpenThreadReference: onOpenThreadReference
                        )
                    }
                }
            }

        case .nestedBulletList(let id, let items):
            let itemSpans = rustDoc?.listItemSpansByBlockID[id]
            let itemMarkers = rustDoc?.listItemMarkersByBlockID[id]
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                    let marker = itemMarkers.flatMap { offset < $0.count ? $0[offset] : nil }
                        ?? (item.indentLevel % 2 == 0 ? "•" : "◦")
                    HStack(alignment: .top, spacing: 6) {
                        Text(marker)
                            .font(ThreadRNFeedStyle.bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        ThreadInlineProseView(
                            source: item.text,
                            precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                            baseFont: ThreadRNFeedStyle.bodyFont,
                            baseColor: proseColor,
                            lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                            insideBorderedSurface: insideBorderedSurface,
                            onOpenThreadReference: onOpenThreadReference
                        )
                    }
                    .padding(.leading, CGFloat(min(item.indentLevel, 4)) * 14)
                }
            }

        case .orderedList(let id, let startIndex, let items):
            let itemSpans = rustDoc?.listItemSpansByBlockID[id]
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                    HStack(alignment: .top, spacing: 6) {
                        Text("\(startIndex + offset).")
                            .font(ThreadRNFeedStyle.bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        ThreadInlineProseView(
                            source: item,
                            precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                            baseFont: ThreadRNFeedStyle.bodyFont,
                            baseColor: proseColor,
                            lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                            insideBorderedSurface: insideBorderedSurface,
                            onOpenThreadReference: onOpenThreadReference
                        )
                    }
                }
            }

        case .nestedOrderedList(let id, let items):
            let itemSpans = rustDoc?.listItemSpansByBlockID[id]
            let itemMarkers = rustDoc?.listItemMarkersByBlockID[id]
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                    let fallbackMarker = item.number > 0
                        ? "\(item.number)."
                        : (item.indentLevel % 2 == 0 ? "•" : "◦")
                    let marker = itemMarkers.flatMap { offset < $0.count ? $0[offset] : nil }
                        ?? fallbackMarker
                    HStack(alignment: .top, spacing: 6) {
                        Text(marker)
                            .font(ThreadRNFeedStyle.bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        ThreadInlineProseView(
                            source: item.text,
                            precomputedSpans: itemSpans.flatMap { offset < $0.count ? $0[offset] : nil },
                            baseFont: ThreadRNFeedStyle.bodyFont,
                            baseColor: proseColor,
                            lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                            insideBorderedSurface: insideBorderedSurface,
                            onOpenThreadReference: onOpenThreadReference
                        )
                    }
                    .padding(.leading, CGFloat(min(item.indentLevel, 4)) * 14)
                }
            }

        case .blockquote(let id, let text):
            // 1:1 RN FeedTextView.setQuoteStyle: 8pt radius, subtle 1pt uniform border/fill, 8pt x 10pt inset
            VStack(alignment: .leading, spacing: 4) {
                if let alert = rustDoc?.blockquoteAlertByBlockID[id] {
                    Text(alert.label)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foreground.color)
                }
                ThreadInlineProseView(
                    source: text,
                    precomputedSpans: rustDoc?.inlineSpansByBlockID[id],
                    baseFont: ThreadRNFeedStyle.bodyFont,
                    baseColor: palette.foregroundMuted.color,
                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                    insideBorderedSurface: true,
                    onOpenThreadReference: onOpenThreadReference
                )
            }
            .padding(.vertical, ThreadRNFeedStyle.blockquoteVerticalPadding)
            .padding(.horizontal, ThreadRNFeedStyle.blockquoteHorizontalPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                insideBorderedSurface
                    ? palette.card.color
                    : ThreadRNFeedStyle.blockquoteBg(for: palette).color
            )
            .clipShape(RoundedRectangle(cornerRadius: ThreadRNFeedStyle.blockquoteCornerRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: ThreadRNFeedStyle.blockquoteCornerRadius, style: .continuous)
                    .strokeBorder(
                        insideBorderedSurface ? Color.clear : ThreadRNFeedStyle.subtleBorder(for: palette).color,
                        lineWidth: ThreadRNFeedStyle.blockquoteBorderWidth
                    )
            )

        case .codeBlock, .table, .details, .mathBlock, .horizontalRule:
            EmptyView()
        }
    }
}

private struct ProseSegmentMediaPreviewModifier: ViewModifier {
    @Binding var item: ThreadMediaItem?
    @StateObject private var loader: ThreadMediaLoader

    init(item: Binding<ThreadMediaItem?>, loadWorkspace: (@MainActor @Sendable (String) async throws -> URL)?) {
        self._item = item
        self._loader = StateObject(wrappedValue: ThreadMediaLoader(loadWorkspace: loadWorkspace))
    }

    func body(content: Content) -> some View {
        content.threadMediaViewer(
            isPresented: Binding(get: { item != nil }, set: { if !$0 { item = nil } }),
            items: item.map { [$0] } ?? [],
            index: 0,
            loader: loader
        )
    }
}
