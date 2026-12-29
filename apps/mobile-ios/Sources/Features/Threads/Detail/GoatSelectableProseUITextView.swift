#if canImport(UIKit)
import UIKit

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
#endif
