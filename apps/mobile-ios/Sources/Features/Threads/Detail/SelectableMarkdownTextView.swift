import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

#if canImport(UIKit)
/// Lightweight `UITextView` subclass that draws RN 1:1 rounded surface + 1pt hairline borders
/// behind contiguous `.goatBlockquoteSurface` attributed ranges without breaking continuous
/// cross-block text selection.
final class GoatSelectableProseUITextView: UITextView {
    static let defaultContainerWidth: CGFloat = 390
    var quoteFillColor: UIColor = .clear
    var quoteBorderColor: UIColor = .clear
    private var lastSyncedLayoutWidth: CGFloat = 0
    private var lastSyncedTextLength: Int = -1
    private var needsTextLayoutSync: Bool = true
    private var drawnSize: CGSize = .zero
    /// Set by a view that made its own TextKit objects; nothing else holds on to it.
    var ownContent: NSTextContentStorage?

    /// The text has a quote or a mark, whose shapes this view draws itself behind the words.
    private(set) var drawsShapes = false
    private lazy var liveViewport = ThreadMarkdownLiveViewport(self)

    /// The reply is still being written, so only the part near the screen is drawn with each piece.
    var isGrowing = false {
        didSet { if oldValue, !isGrowing { liveViewport.finish() } }
    }

    func stopGrowingWithoutDrawing() {
        guard isGrowing else { return }
        liveViewport.forget()
        isGrowing = false
    }

    @available(iOS 27.0, *)
    override func viewportBounds(for textViewportLayoutController: NSTextViewportLayoutController) -> CGRect {
        let all = super.viewportBounds(for: textViewportLayoutController)
        return isGrowing ? liveViewport.bounds(within: all) : all
    }

    func markTextLayoutDirty() {
        needsTextLayoutSync = true
    }

    /// Everything is drawn again.
    func textWasReplaced() {
        drawsShapes = Self.hasShapes(textStorage)
        if isGrowing { liveViewport.textChanged() }
        setNeedsDisplay()
    }

    /// TextKit draws the paragraphs in the viewport. setNeedsDisplay() would also draw this view's own layer, which is as high
    /// as the reply and empty without shapes. Before iOS 27 the viewport is the whole reply, and everything is drawn as it was.
    func textGrew(by addition: NSAttributedString) {
        guard #available(iOS 27.0, *) else { return textWasReplaced() }
        if isGrowing { liveViewport.textChanged() }
        if !drawsShapes { drawsShapes = Self.hasShapes(addition) }
        redrawShapes()
    }

    /// Only this view's own layer, which holds the shapes. The words are in views of their own.
    private func redrawShapes() {
        if drawsShapes { layer.setNeedsDisplay() }
    }

    private static func hasShapes(_ text: NSAttributedString) -> Bool {
        var found = false
        text.enumerateAttributes(in: NSRange(location: 0, length: text.length)) { attributes, _, stop in
            guard attributes[.goatBlockquoteSurface] != nil || attributes[.goatMark] != nil else { return }
            found = true
            stop.pointee = true
        }
        return found
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        if drawnSize != bounds.size {
            // Lines break elsewhere in another width. A view that only got higher needs its shapes and nothing else.
            if drawnSize.width != bounds.width { setNeedsDisplay() } else { redrawShapes() }
            drawnSize = bounds.size
        }
        let targetWidth = bounds.width > 0 ? bounds.width : textContainer.size.width
        guard targetWidth > 0 else { return }
        let widthChanged = abs(textContainer.size.width - targetWidth) > 0.5
        if widthChanged || textContainer.size.height < bounds.height {
            textContainer.size = CGSize(width: targetWidth, height: .greatestFiniteMagnitude)
        }
        let currentLength = textStorage.length
        if needsTextLayoutSync || widthChanged || abs(lastSyncedLayoutWidth - targetWidth) > 0.5 || lastSyncedTextLength != currentLength {
            syncTextLayoutIfNeeded(width: targetWidth)
        }
        if isGrowing { liveViewport.keepUp() }
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if isGrowing { liveViewport.detach() }
        guard window != nil else { return }
        ensurePositiveContainerWidth(fallback: window?.windowScene?.screen.bounds.width ?? Self.defaultContainerWidth)
        needsTextLayoutSync = true
        setNeedsLayout()
        setNeedsDisplay()
    }

    func ensurePositiveContainerWidth(fallback: CGFloat = GoatSelectableProseUITextView.defaultContainerWidth) {
        let preferred = bounds.width > 0
            ? bounds.width
            : (fallback.isFinite && fallback > 0 ? fallback : Self.defaultContainerWidth)
        if textContainer.size.width <= 0 || (bounds.width > 0 && abs(textContainer.size.width - bounds.width) > 0.5) {
            textContainer.size = CGSize(width: preferred, height: .greatestFiniteMagnitude)
            needsTextLayoutSync = true
        }
    }

    func syncTextLayoutIfNeeded(width: CGFloat? = nil) {
        guard textStorage.length > 0 else {
            lastSyncedTextLength = 0
            needsTextLayoutSync = false
            return
        }
        let targetWidth = width ?? (bounds.width > 0 ? bounds.width : textContainer.size.width)
        let effectiveWidth = targetWidth > 0 ? targetWidth : Self.defaultContainerWidth
        if textContainer.size.width <= 0 || abs(textContainer.size.width - effectiveWidth) > 0.5 {
            textContainer.size = CGSize(width: effectiveWidth, height: .greatestFiniteMagnitude)
        }
        if let layoutManager = textLayoutManager {
            layoutManager.ensureLayout(for: layoutManager.documentRange)
            layoutManager.textViewportLayoutController.layoutViewport()
        }
        lastSyncedLayoutWidth = effectiveWidth
        lastSyncedTextLength = textStorage.length
        needsTextLayoutSync = false
    }

    override func draw(_ rect: CGRect) {
        drawBlockquoteSurfaces()
        drawMarks()
        super.draw(rect)
    }

    private func drawBlockquoteSurfaces() {
        let attributed = textStorage
        guard attributed.length > 0 else { return }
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
    var highlightInlineTokens: Bool = false
    /// The sizes of a reply that is still being written, which stay out of the cache of the settled rows.
    var liveSizes: SelectableMarkdownSizeCache?
    var appendsInPlace = ThreadMarkdownLiveText.appendsInPlace
    let onOpenURL: (URL) -> Void
    let onPerformMenuAction: (ThreadFeedLinkMenu.Action) -> Void
    var quote: MessageSelectionQuote? = nil
    var bubbleMenu: MessageBubbleMenu? = nil
    /// Who wrote the words, which VoiceOver reads before them.
    var speaker: String? = nil

    func makeCoordinator() -> Coordinator { Coordinator() }

    private static func makeConfiguredTextView(appendsInPlace: Bool) -> GoatSelectableProseUITextView {
        let view = appendsInPlace ? GoatSelectableProseUITextView.endless() : GoatSelectableProseUITextView()
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        // Not .redraw: that draws every paragraph again whenever a growing reply gets a line. See layoutSubviews.
        if #available(iOS 27.0, *) { view.contentMode = .topLeft } else { view.contentMode = .redraw }
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.textContainer.maximumNumberOfLines = 0
        view.textContainer.lineBreakMode = .byWordWrapping
        view.textContainer.widthTracksTextView = true
        view.textContainer.size = CGSize(
            width: GoatSelectableProseUITextView.defaultContainerWidth,
            height: .greatestFiniteMagnitude
        )
        view.linkTextAttributes = [:]
        view.dataDetectorTypes = []
        view.showsVerticalScrollIndicator = false
        view.showsHorizontalScrollIndicator = false
        // The string is built at the scaled size (GoatDynamicTypeMetrics), which also carries the in-app Text size.
        // UIKit's own scaling knows only the system size and would be applied on top of it.
        view.adjustsFontForContentSizeCategory = false
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.setContentHuggingPriority(.required, for: .vertical)
        view.addGestureRecognizer(MessageSelectionTouch())
        view.stopTextDrag()
        return view
    }

    func makeUIView(context: Context) -> GoatSelectableProseUITextView {
        // Allocate a fresh view per SwiftUI host instead of reparenting pooled TextKit 2 UITextViews across
        // LazyVStack PlatformViewHosts (which leaves recycled cells blank white on iOS 18/26/27 until keyboard resize).
        let view = Self.makeConfiguredTextView(appendsInPlace: appendsInPlace)
        view.delegate = context.coordinator
        return view
    }

    static func dismantleUIView(_ uiView: GoatSelectableProseUITextView, coordinator: Coordinator) {
        resetForReuse(uiView, coordinator: coordinator)
    }

    static func resetForReuse(_ uiView: GoatSelectableProseUITextView, coordinator: Coordinator) {
        if uiView.isFirstResponder {
            uiView.resignFirstResponder()
        }
        uiView.delegate = nil
        uiView.stopGrowingWithoutDrawing()
        uiView.selectedTextRange = nil
        uiView.attributedText = nil
        uiView.quoteFillColor = .clear
        uiView.quoteBorderColor = .clear
        uiView.contentOffset = .zero
        uiView.frame = .zero
        // Keep a positive container width on reset: width == 0 causes TextKit 2 to treat layout as unconstrained/empty
        // and paint blank white on reuse until an external bounds change (like keyboard presentation) fires.
        uiView.textContainer.size = CGSize(
            width: GoatSelectableProseUITextView.defaultContainerWidth,
            height: .greatestFiniteMagnitude
        )
        uiView.markTextLayoutDirty()
        uiView.invalidateIntrinsicContentSize()
        uiView.setNeedsLayout()
        coordinator.lastAppliedCacheKey = nil
        coordinator.lastAppliedText = nil
        coordinator.lastAppliedHighlightInlineTokens = false
        coordinator.menusByKey = [:]
        coordinator.menuOnlyLinks = []
        coordinator.onOpenURL = { _ in }
        coordinator.onPerformMenuAction = { _ in }
        coordinator.quote = nil
        coordinator.bubbleMenu = nil
    }

    private func needsApply(_ coordinator: Coordinator) -> Bool {
        coordinator.lastAppliedCacheKey != result.cacheKey || coordinator.lastAppliedHighlightInlineTokens != highlightInlineTokens
    }

    func updateUIView(_ view: GoatSelectableProseUITextView, context: Context) {
        if view.delegate !== context.coordinator {
            view.delegate = context.coordinator
        }
        context.coordinator.menusByKey = result.menusByKey
        context.coordinator.menuOnlyLinks = result.menuOnlyLinks
        context.coordinator.onOpenURL = onOpenURL
        context.coordinator.onPerformMenuAction = onPerformMenuAction
        context.coordinator.quote = quote
        if context.coordinator.bubbleMenu != bubbleMenu { view.accessibilityCustomActions = bubbleMenu?.accessibilityActions }
        context.coordinator.bubbleMenu = bubbleMenu
        if view.accessibilityLabel != speaker { view.accessibilityLabel = speaker }

        if view.quoteFillColor != quoteFillColor || view.quoteBorderColor != quoteBorderColor {
            view.quoteFillColor = quoteFillColor
            view.quoteBorderColor = quoteBorderColor
            view.setNeedsDisplay()
        }

        view.isGrowing = liveSizes != nil
        // Avoid reassigning `attributedText` when the cached prose result is unchanged so active
        // iOS selection handles are never interrupted during parent SwiftUI re-renders.
        if needsApply(context.coordinator) {
            view.ensurePositiveContainerWidth(fallback: view.window?.windowScene?.screen.bounds.width ?? GoatSelectableProseUITextView.defaultContainerWidth)
            show(in: view, context.coordinator)
            // Without a size yet, this would lay the text out for a width it does not get. The measurement does it for the right one.
            if view.bounds.width > 0 { view.syncTextLayoutIfNeeded() }
            view.invalidateIntrinsicContentSize()
            view.setNeedsLayout()
        } else {
            view.ensurePositiveContainerWidth(fallback: view.window?.windowScene?.screen.bounds.width ?? GoatSelectableProseUITextView.defaultContainerWidth)
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: GoatSelectableProseUITextView, context: Context) -> CGSize? {
        let fallbackWidth = uiView.window?.windowScene?.screen.bounds.width ?? GoatSelectableProseUITextView.defaultContainerWidth
        let sizeCache = liveSizes
            ?? (highlightInlineTokens ? SelectableMarkdownSizing.highlightedSizeCache : SelectableMarkdownSizeCache.shared)
        let resolved = SelectableMarkdownSizing.resolveSizeCached(
            cacheKey: result.cacheKey,
            proposal: proposal,
            fallbackWidth: fallbackWidth,
            shrinkWrapsWidth: shrinkWrapsWidth,
            cache: sizeCache
        ) { measureWidth in
            if needsApply(context.coordinator) {
                show(in: uiView, context.coordinator)
            }
            let savedSize = uiView.textContainer.size
            // Setting a size lays the whole text out again, so a container that has this size already is left alone.
            let measureSize = CGSize(width: measureWidth, height: .greatestFiniteMagnitude)
            let resizes = savedSize != measureSize
            if resizes { uiView.textContainer.size = measureSize }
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
            let attr = uiView.textStorage
            if attr.length > 0, (attr.attribute(.goatBlockquoteSurface, at: attr.length - 1, effectiveRange: nil) as? Bool) == true {
                height += 6
            }
            if !resizes || (uiView.bounds.width <= 0 && measureWidth < SelectableMarkdownSizing.maxMeasureWidth) {
                // Nothing to put back. A view that has no size yet is about to get this one, and its text is laid out for it now.
            } else if savedSize.width > 0 {
                uiView.textContainer.size = savedSize
            } else if uiView.bounds.width > 0 {
                uiView.textContainer.size = CGSize(width: uiView.bounds.width, height: .greatestFiniteMagnitude)
            } else {
                uiView.textContainer.size = CGSize(width: measureWidth, height: .greatestFiniteMagnitude)
            }
            return CGSize(width: measuredWidth, height: height)
        }
        // Only sync container width & TextKit 2 layout on concrete finite proposals (never `.infinity` / `nil` probes)
        // so scrolled-in LazyVStack cells paint immediately without clipping right-edge text.
        if let proposedWidth = proposal.width, proposedWidth.isFinite, proposedWidth > 1 {
            let concreteWidth = uiView.bounds.width > 0 ? uiView.bounds.width : resolved.width
            if needsApply(context.coordinator) {
                let size = CGSize(width: concreteWidth, height: .greatestFiniteMagnitude)
                if uiView.textContainer.size != size { uiView.textContainer.size = size }
                show(in: uiView, context.coordinator)
                uiView.syncTextLayoutIfNeeded(width: concreteWidth)
            } else if uiView.textContainer.size.width <= 0 || abs(uiView.textContainer.size.width - concreteWidth) > 0.5 {
                uiView.textContainer.size = CGSize(width: concreteWidth, height: .greatestFiniteMagnitude)
                uiView.syncTextLayoutIfNeeded(width: concreteWidth)
            }
        }
        return resolved
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var lastAppliedCacheKey: ThreadMarkdownProseCacheKey?
        var lastAppliedText: NSAttributedString?
        var lastAppliedHighlightInlineTokens: Bool = false
        var menusByKey: [String: ThreadFeedLinkMenu] = [:]
        var menuOnlyLinks: Set<String> = []
        var onOpenURL: (URL) -> Void = { _ in }
        var onPerformMenuAction: (ThreadFeedLinkMenu.Action) -> Void = { _ in }
        var quote: MessageSelectionQuote?
        var bubbleMenu: MessageBubbleMenu?

        func textView(
            _ textView: UITextView,
            primaryActionFor textItem: UITextItem,
            defaultAction: UIAction
        ) -> UIAction? {
            guard let url = textItem.linkedURL else { return defaultAction }
            if menuOnlyLinks.contains(url.absoluteString) { return nil }
            let open = onOpenURL
            return UIAction { _ in open(url) }
        }

        func textView(
            _ textView: UITextView,
            menuConfigurationFor textItem: UITextItem,
            defaultMenu: UIMenu
        ) -> UITextItem.MenuConfiguration? {
            guard let url = textItem.linkedURL else { return nil }
            guard let menu = menusByKey[url.absoluteString] else {
                // UIKit's own menu for an icon is about the image.
                if textItem.isLinkIcon {
                    return UITextItem.MenuConfiguration(menu: LinkIconTextAttachment.menu(for: url, open: onOpenURL, perform: onPerformMenuAction))
                }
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
    @Environment(\.threadFeedHighlightInlineTokens) private var highlightInlineTokens
    @Environment(\.threadMarkdownIsTransient) private var isTransient
    @Environment(\.messageSelectionQuote) private var selectionQuote
    @Environment(\.messageBubbleMenu) private var bubbleMenu
    @Environment(\.threadProseInk) private var ink
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.openURL) private var parentOpenURL
    @State private var mediaPreview: ThreadMediaItem?
    @State private var live = ThreadMarkdownLiveProse()

    let entries: [ThreadMarkdownProseEntry]
    let rustDoc: RustRichMarkdownParsedDocument?
    let isMutedProse: Bool
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    var body: some View {
        // The text view skips a string whose key it already shows, and the key does not name the Render math choice.
        content.id(GoatReadingPreferences.shared.rendersMath)
            .modifier(ProseSegmentMediaPreviewModifier(item: $mediaPreview, loadWorkspace: workspaceMediaLoader))
    }

    private var metrics: GoatDynamicTypeMetrics { GoatReadingPreferences.shared.metrics(for: dynamicTypeSize) }
    private var bodyFont: Font { .system(size: metrics.pointSize(ThreadRNFeedStyle.bodyDesignSize)) }
    private var bodyLineSpacing: CGFloat { metrics.lineSpacing(4, for: ThreadRNFeedStyle.bodyDesignSize) }

    /// Always passed on, since the cache for unparsed text does not tell two sizes of the system font apart.
    private func spans(_ parsed: [MarkdownInlineSpan]?, for source: String) -> [MarkdownInlineSpan] {
        parsed ?? RustRichMarkdownBridge.parseInlineSpansCached(source, transient: isTransient)
    }

    private func headingFont(for level: Int) -> Font {
        let sizes = ThreadRNFeedStyle.headingDesignSizes
        return .system(size: metrics.pointSize(sizes[max(0, min(sizes.count - 1, level - 1))]), weight: .bold)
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
                fontSize: metrics.pointSize(ThreadRNFeedStyle.bodyDesignSize),
                workspaceRoot: workspaceRoot,
                canOpenFeedFile: openFeedFile != nil,
                canOpenFeedMedia: workspaceMediaLoader != nil,
                live: isTransient ? live : nil,
                ink: ink
            )
            let displayResult: ThreadMarkdownProseRenderResult = if highlightInlineTokens {
                ThreadMarkdownProseRenderResult(
                    attributedString: ComposerInlineTokens.applyingHighlightsCached(
                        to: built.attributedString,
                        cacheKey: built.cacheKey,
                        isDark: ThreadRNFeedStyle.isDark(palette)
                    ),
                    menusByKey: built.menusByKey,
                    menuOnlyLinks: built.menuOnlyLinks,
                    cacheKey: built.cacheKey
                )
            } else {
                built
            }
            let quoteFill = UIColor(
                insideBorderedSurface ? palette.card.color : ThreadRNFeedStyle.blockquoteBg(for: palette).color
            )
            let quoteBorder = insideBorderedSurface
                ? UIColor.clear
                : UIColor(ThreadRNFeedStyle.subtleBorder(for: palette).color)
            SelectableMarkdownTextView(
                result: displayResult,
                quoteFillColor: quoteFill,
                quoteBorderColor: quoteBorder,
                shrinkWrapsWidth: insideBorderedSurface,
                highlightInlineTokens: highlightInlineTokens,
                liveSizes: isTransient ? live.sizes(for: built.cacheKey) : nil,
                onOpenURL: openFromTextView,
                onPerformMenuAction: performLinkAction,
                quote: selectionQuote,
                bubbleMenu: bubbleMenu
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
        let proseColor = isMutedProse ? palette.foregroundMuted.color : (ink ?? palette.foreground).color
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
                switch entry {
                case .syntheticParagraph(_, let text):
                    ThreadInlineProseView(
                        source: text,
                        precomputedSpans: spans(nil, for: text),
                        baseFont: bodyFont,
                        baseColor: proseColor,
                        lineSpacing: bodyLineSpacing,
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
                precomputedSpans: spans(rustDoc?.inlineSpansByBlockID[id], for: text),
                baseFont: headingFont(for: level),
                baseColor: proseColor,
                lineSpacing: 3,
                insideBorderedSurface: insideBorderedSurface,
                onOpenThreadReference: onOpenThreadReference
            )
            .padding(.top, level <= 2 ? 4 : 2)
            .accessibilityAddTraits(.isHeader)

        case .paragraph(let id, let text):
            if highlightInlineTokens,
               ComposerInlineTokens.canUsePlainStaticHighlight(for: text) {
                Text(ComposerInlineTokens.highlightedSwiftUIString(
                    text,
                    baseFont: bodyFont,
                    baseColor: proseColor,
                    isDark: ThreadRNFeedStyle.isDark(palette)
                ))
                .lineSpacing(bodyLineSpacing)
                .fixedSize(horizontal: false, vertical: true)
            } else {
                ThreadInlineProseView(
                    source: text,
                    precomputedSpans: spans(rustDoc?.inlineSpansByBlockID[id], for: text),
                    baseFont: bodyFont,
                    baseColor: proseColor,
                    lineSpacing: bodyLineSpacing,
                    insideBorderedSurface: insideBorderedSurface,
                    onOpenThreadReference: onOpenThreadReference
                )
            }

        case .bulletList(let id, let items):
            let itemSpans = rustDoc?.listItemSpansByBlockID[id]
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                    HStack(alignment: .top, spacing: 6) {
                        Text("•")
                            .font(bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                        ThreadInlineProseView(
                            source: item,
                            precomputedSpans: spans(itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }, for: item),
                            baseFont: bodyFont,
                            baseColor: proseColor,
                            lineSpacing: bodyLineSpacing,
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
                            .font(bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        ThreadInlineProseView(
                            source: item.text,
                            precomputedSpans: spans(itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }, for: item.text),
                            baseFont: bodyFont,
                            baseColor: proseColor,
                            lineSpacing: bodyLineSpacing,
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
                            .font(bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        ThreadInlineProseView(
                            source: item,
                            precomputedSpans: spans(itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }, for: item),
                            baseFont: bodyFont,
                            baseColor: proseColor,
                            lineSpacing: bodyLineSpacing,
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
                            .font(bodyFont)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                        ThreadInlineProseView(
                            source: item.text,
                            precomputedSpans: spans(itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }, for: item.text),
                            baseFont: bodyFont,
                            baseColor: proseColor,
                            lineSpacing: bodyLineSpacing,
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
                        .goatScaledFont(size: 12, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                }
                ThreadInlineProseView(
                    source: text,
                    precomputedSpans: spans(rustDoc?.inlineSpansByBlockID[id], for: text),
                    baseFont: bodyFont,
                    baseColor: palette.foregroundMuted.color,
                    lineSpacing: bodyLineSpacing,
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
