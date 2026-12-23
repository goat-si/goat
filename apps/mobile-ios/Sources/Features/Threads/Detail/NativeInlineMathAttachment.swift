import CoreGraphics
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// One piece of an inline formula, laid out for its size.
struct NativeInlineMathPiece {
    let box: NativeMathBox
    let color: CGColor
    /// Whole points, so the baseline falls between two rows of pixels.
    let size: CGSize
    let descent: CGFloat
    fileprivate let leading: CGFloat
    /// The name of its image in the cache.
    fileprivate let key: String

    /// The piece drawn at ratio of its size. Only the cache keeps the image, and it is no larger than what is shown, so a
    /// long conversation full of formulas holds no bitmaps of its own.
    func image(ratio: CGFloat = 1) -> CGImage? {
        let name = "\(key)|\(Int((ratio * 1_000).rounded()))" as NSString
        if let image = NativeInlineMath.images.object(forKey: name) { return image }
        let scale = NativeInlineMath.imageScale * ratio
        guard let context = CGContext(
            data: nil, width: max(1, Int((size.width * scale).rounded())), height: max(1, Int((size.height * scale).rounded())),
            bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.scaleBy(x: scale, y: -scale)
        context.translateBy(x: leading, y: -descent)
        NativeMathCanvas.draw(box, in: context, color: color)
        guard let image = context.makeImage() else { return nil }
        NativeInlineMath.images.setObject(image, forKey: name, cost: image.bytesPerRow * image.height)
        return image
    }
}

/// An inline formula ("$...$" or "\(...\)") as images that stand on the baseline of the text around them.
enum NativeInlineMath {
    /// Pixels to a point, enough for every iPhone.
    static let imageScale: CGFloat = 3
    /// A formula wider than this many ems may be cut between two terms, so that the line can wrap.
    private static let unbrokenEms: CGFloat = 10
    /// Room above, below and beside the box for strokes and slanted letters that reach past it.
    private static let margin: CGFloat = 1
    /// Points covered by one formula, several times a full line of tall fractions. Text from anyone may hold larger ones,
    /// and those show their source.
    private static let maximumArea: CGFloat = 200_000
    /// Ems of a piece that cannot be cut. Shrunk to the line of a phone, its text is then still about 7 points.
    private static let maximumEms: CGFloat = 50

    private final class Entry: @unchecked Sendable {
        let pieces: [NativeInlineMathPiece]
        init(_ pieces: [NativeInlineMathPiece]) { self.pieces = pieces }
    }

    // NSCache is safe to use from any thread.
    private nonisolated(unsafe) static let layouts: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 256
        return cache
    }()
    fileprivate nonisolated(unsafe) static let images: NSCache<NSString, CGImage> = {
        let cache = NSCache<NSString, CGImage>()
        cache.totalCostLimit = 16 * 1_024 * 1_024
        return cache
    }()

    static func trimMemory() {
        layouts.removeAllObjects()
        images.removeAllObjects()
    }

    /// Nil when Render math is off or the formula is outside the supported LaTeX: the caller then shows the source.
    static func pieces(_ latex: String, size: CGFloat, color: CGColor, width: CGFloat? = nil) -> [NativeInlineMathPiece]? {
        // Read before the cache, which knows nothing of the setting.
        guard GoatReadingPreferences.shared.rendersMath else { return nil }
        let unbroken = min(size * unbrokenEms, width ?? .greatestFiniteMagnitude)
        let ink = (color.components ?? []).map { "\($0)" }.joined(separator: ",")
        let key = "\(size)|\(unbroken)|\(ink)|\(latex)"
        if let entry = layouts.object(forKey: key as NSString) { return entry.pieces.isEmpty ? nil : entry.pieces }
        let boxes = boxes(latex, size: size, unbrokenWidth: unbroken)
        let pieces = boxes.enumerated().map { index, box in
            // Cut edges already hold half of the space after the operator.
            let leading = index == 0 ? margin : 0, trailing = index == boxes.count - 1 ? margin : 0
            let descent = ceil(box.descent + margin)
            return NativeInlineMathPiece(
                box: box, color: color, size: CGSize(width: ceil(box.width + leading + trailing), height: ceil(box.ascent + margin) + descent),
                descent: descent, leading: leading, key: "\(index)|\(key)"
            )
        }
        layouts.setObject(Entry(pieces), forKey: key as NSString)
        return pieces.isEmpty ? nil : pieces
    }

    /// The boxes of a formula in a line of text, empty when it cannot be set.
    static func boxes(_ latex: String, size: CGFloat, unbrokenWidth: CGFloat) -> [NativeMathBox] {
        guard let node = try? NativeMathParser.parse(latex) else { return [] }
        let boxes = NativeMathLayout.inlinePieces(node, size: size, unbrokenWidth: unbrokenWidth)
        guard boxes.allSatisfy({ !$0.drawings.isEmpty && $0.width > 0 && $0.width <= size * maximumEms && $0.height > 0 }),
              boxes.reduce(0, { $0 + $1.width * $1.height }) <= maximumArea
        else { return [] }
        return boxes
    }

    /// The source as it is copied.
    static func source(_ latex: String) -> String { "$\(latex)$" }

    static func spoken(_ latex: String) -> String { NativeMathBlockView.label(latex, locale: GoatL10n.activeLocale) }
}

/// A piece of an inline formula in an attributed string. It keeps the LaTeX, which the text views copy and read aloud.
final class NativeInlineMathAttachment: NSTextAttachment {
    let latex: String
    /// The place of this piece in its formula. Only the first piece stands for the source.
    let index: Int
    private let piece: NativeInlineMathPiece

    private init(latex: String, index: Int, piece: NativeInlineMathPiece) {
        self.latex = latex
        self.index = index
        self.piece = piece
        super.init(data: nil, ofType: nil)
        bounds = CGRect(origin: CGPoint(x: 0, y: -piece.descent), size: piece.size)
    }

    required init?(coder: NSCoder) { nil }

    /// A formula as attachments on the baseline of text in font. When it cannot be set, or Render math is off, this is its
    /// source as code, in the given source style.
    @MainActor
    static func attributedString(
        for latex: String,
        font: ThreadMarkdownPlatformFont,
        color: ThreadMarkdownPlatformColor,
        sourceFont: ThreadMarkdownPlatformFont,
        sourceColor: ThreadMarkdownPlatformColor,
        sourceBackground: ThreadMarkdownPlatformColor,
        attributes: [NSAttributedString.Key: Any] = [:]
    ) -> NSAttributedString {
        let ink = color.cgColor
        guard let pieces = NativeInlineMath.pieces(latex, size: font.pointSize, color: ink) else {
            var source = attributes
            source[.font] = sourceFont
            source[.foregroundColor] = sourceColor
            source[.backgroundColor] = sourceBackground
            // A line break here would end the paragraph.
            let text = latex.replacingOccurrences(of: "\n", with: " ")
            return NSAttributedString(string: "\u{00A0}\(text)\u{00A0}", attributes: source)
        }
        let result = NSMutableAttributedString()
        for (index, piece) in pieces.enumerated() {
            result.append(NSAttributedString(attachment: NativeInlineMathAttachment(latex: latex, index: index, piece: piece)))
        }
        var all = attributes
        all[.font] = font
        all[.foregroundColor] = color
        result.addAttributes(all, range: NSRange(location: 0, length: result.length))
        return result
    }

    // MARK: Size and image

    /// A piece that cannot be cut, such as a wide matrix, shrinks to the line. TextKit proposes the whole width of the
    /// container, with the indents of a list or a quote still in it.
    private func fitted(to lineWidth: CGFloat, style: NSParagraphStyle?, padding: CGFloat) -> CGRect {
        var width = lineWidth - padding * 2
        if let style {
            if style.tailIndent > 0 { width = min(width, style.tailIndent) } else { width += style.tailIndent }
            width -= max(style.headIndent, style.firstLineHeadIndent)
        }
        let ratio = width > 1 && width < piece.size.width ? width / piece.size.width : 1
        return CGRect(x: 0, y: -piece.descent * ratio, width: piece.size.width * ratio, height: piece.size.height * ratio)
    }

    // TextKit 1
    override func attachmentBounds(
        for textContainer: NSTextContainer?, proposedLineFragment lineFrag: CGRect, glyphPosition position: CGPoint, characterIndex charIndex: Int
    ) -> CGRect {
        var style: NSParagraphStyle?
        // A TextKit 2 container is not asked for a layout manager.
        if let textContainer, textContainer.textLayoutManager == nil, let storage = textContainer.layoutManager?.textStorage, charIndex < storage.length {
            style = storage.attribute(.paragraphStyle, at: charIndex, effectiveRange: nil) as? NSParagraphStyle
        }
        return fitted(to: lineFrag.width, style: style, padding: textContainer?.lineFragmentPadding ?? 0)
    }

    override func image(forBounds imageBounds: CGRect, textContainer: NSTextContainer?, characterIndex charIndex: Int) -> ThreadMarkdownPlatformImage? {
        image(width: imageBounds.width)
    }

    // TextKit 2
    override func attachmentBounds(
        for attributes: [NSAttributedString.Key: Any], location: any NSTextLocation, textContainer: NSTextContainer?,
        proposedLineFragment: CGRect, position: CGPoint
    ) -> CGRect {
        fitted(
            to: proposedLineFragment.width, style: attributes[.paragraphStyle] as? NSParagraphStyle,
            padding: textContainer?.lineFragmentPadding ?? 0
        )
    }

    override func image(
        for bounds: CGRect, attributes: [NSAttributedString.Key: Any], location: any NSTextLocation, textContainer: NSTextContainer?
    ) -> ThreadMarkdownPlatformImage? {
        image(width: bounds.width)
    }

    private func image(width: CGFloat) -> ThreadMarkdownPlatformImage? {
        guard width > 0, let image = piece.image(ratio: min(1, width / piece.size.width)) else { return nil }
        #if canImport(UIKit)
        return UIImage(cgImage: image, scale: NativeInlineMath.imageScale, orientation: .up)
        #else
        return NSImage(cgImage: image, size: CGSize(width: width, height: piece.size.height * width / piece.size.width))
        #endif
    }

    // MARK: Equality

    /// Text built again for the same formula is equal, so a text view keeps its selection.
    override func isEqual(_ object: Any?) -> Bool {
        guard let other = object as? NativeInlineMathAttachment else { return false }
        return latex == other.latex && index == other.index && piece.color == other.piece.color && piece.box == other.piece.box
    }

    override var hash: Int {
        var hasher = Hasher()
        hasher.combine(latex)
        hasher.combine(index)
        return hasher.finalize()
    }

    // MARK: Copy and VoiceOver

    /// The text of a range with each formula written out, or nil when the range has no formula. A formula cut into pieces
    /// is written once.
    static func writingFormulas(
        in text: NSAttributedString, range: NSRange, as write: (String) -> String = NativeInlineMath.source
    ) -> NSAttributedString? {
        let part = NSMutableAttributedString(attributedString: text.attributedSubstring(from: range))
        var formulas: [(range: NSRange, latex: String?)] = []
        var previous: (end: Int, index: Int, latex: String)?
        part.enumerateAttribute(.attachment, in: NSRange(location: 0, length: part.length)) { value, range, _ in
            guard let math = value as? NativeInlineMathAttachment else { return }
            // Equal neighbors, as in "$x$$x$", share one range.
            for location in range.location..<NSMaxRange(range) {
                let continues = previous.map { $0.end == location && $0.index + 1 == math.index && $0.latex == math.latex } == true
                formulas.append((NSRange(location: location, length: 1), continues ? nil : math.latex))
                previous = (location + 1, math.index, math.latex)
            }
        }
        guard !formulas.isEmpty else { return nil }
        for formula in formulas.reversed() {
            var attributes = part.attributes(at: formula.range.location, effectiveRange: nil)
            attributes[.attachment] = nil
            let source = formula.latex.map(write) ?? ""
            part.replaceCharacters(in: formula.range, with: NSAttributedString(string: source, attributes: attributes))
        }
        return part
    }
}

#if canImport(UIKit)
extension NativeInlineMathAttachment {
    /// What Copy puts on the pasteboard for a selection with formulas, or nil to leave the copy to UIKit.
    static func pasteboardItem(for text: NSAttributedString?, range: NSRange) -> [String: Any]? {
        guard let text, range.length > 0, NSMaxRange(range) <= text.length, let copied = writingFormulas(in: text, range: range) else { return nil }
        var item: [String: Any] = ["public.utf8-plain-text": copied.string]
        // Rich text keeps the links and weights around the formula.
        if let rich = try? copied.data(
            from: NSRange(location: 0, length: copied.length), documentAttributes: [.documentType: NSAttributedString.DocumentType.rtf]
        ) { item["public.rtf"] = rich }
        return item
    }

    /// What VoiceOver reads for a text with formulas, or nil when it has none. UIKit reads nothing for an attachment.
    static func spokenText(of text: NSAttributedString?) -> String? {
        guard let text else { return nil }
        return writingFormulas(in: text, range: NSRange(location: 0, length: text.length), as: NativeInlineMath.spoken)?.string
    }
}

/// The feed's text views copy a formula as its LaTeX and read it aloud. UIKit alone would do neither.
extension GoatSelectableProseUITextView {
    override func copy(_ sender: Any?) {
        guard let item = NativeInlineMathAttachment.pasteboardItem(for: attributedText, range: selectedRange) else { return super.copy(sender) }
        UIPasteboard.general.items = [item]
    }

    override var accessibilityValue: String? {
        get { NativeInlineMathAttachment.spokenText(of: attributedText) ?? super.accessibilityValue }
        set { super.accessibilityValue = newValue }
    }
}

final class NativeInlineMathTextView: UITextView {
    override func copy(_ sender: Any?) {
        guard let item = NativeInlineMathAttachment.pasteboardItem(for: attributedText, range: selectedRange) else { return super.copy(sender) }
        UIPasteboard.general.items = [item]
    }

    override var accessibilityValue: String? {
        get { NativeInlineMathAttachment.spokenText(of: attributedText) ?? super.accessibilityValue }
        set { super.accessibilityValue = newValue }
    }
}
#endif

// MARK: - SwiftUI

extension NativeInlineMath {
    /// SwiftUI text gives no line width, and this much fits a phone beside its margins.
    static let defaultMaximumWidth: CGFloat = 300

    /// A formula inside a SwiftUI text, or nil when its source should be shown. SwiftUI adds the offset to the height of the
    /// image, so the line is taller than it must be. The live feed on iOS uses NativeInlineMathProse, which has exact lines.
    static func text(_ latex: String, size: CGFloat, color: Color, maximumWidth: CGFloat = defaultMaximumWidth) -> Text? {
        #if canImport(UIKit)
        let ink = UIColor(color).cgColor
        #else
        let ink = NSColor(color).cgColor
        #endif
        guard let pieces = pieces(latex, size: size, color: ink, width: maximumWidth) else { return nil }
        var result = Text(verbatim: "")
        for (index, piece) in pieces.enumerated() {
            let ratio = min(1, max(1, maximumWidth) / piece.size.width)
            guard let drawn = piece.image(ratio: ratio) else { return nil }
            // VoiceOver reads the formula once.
            let image = index == 0
                ? Image(drawn, scale: imageScale, label: Text(verbatim: spoken(latex)))
                : Image(decorative: drawn, scale: imageScale)
            result = result + Text(image).baselineOffset(-piece.descent * ratio)
        }
        return result
    }

    static func isSet(in spans: [MarkdownInlineSpan]) -> Bool {
        guard GoatReadingPreferences.shared.rendersMath else { return false }
        return spans.contains { if case .inlineMath = $0 { true } else { false } }
    }
}

#if canImport(UIKit)
/// Text with formulas in a UIKit text view: exact baselines, selection, Copy and VoiceOver, none of which SwiftUI text has
/// for images.
struct NativeInlineMathProse: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.multilineTextAlignment) private var alignment
    @Environment(\.openURL) private var openURL
    let spans: [MarkdownInlineSpan]
    var styles: MarkdownSpanStyles = [:]
    let font: ThreadSelectableFontSpec
    let baseColor: Color
    let inlineCodeBackground: Color
    var lineSpacing: CGFloat = 0
    let canOpenFeedFile: Bool
    /// False inside a button, which then gets the touches and the spoken text.
    var takesTouches = true

    var body: some View {
        let text = text
        let view = ThreadSelectableProseText(text: text, menus: [:], menuOnlyLinks: [], open: { openURL($0) }, perform: { _ in })
        if takesTouches {
            view
        } else {
            view.allowsHitTesting(false)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Text(verbatim: NativeInlineMathAttachment.spokenText(of: text) ?? text.string))
        }
    }

    private var text: NSAttributedString {
        let text = NSMutableAttributedString(attributedString: ThreadInlineMarkdownRenderer.uiAttributedString(
            from: spans, styles: styles, font: font, menuLinks: [], palette: palette, baseColor: baseColor,
            inlineCodeBackground: inlineCodeBackground, chipBackground: palette.groupedCard.color, lineSpacing: lineSpacing,
            canOpenFeedFile: canOpenFeedFile, canOpenFeedMedia: false
        ))
        guard alignment != .leading, text.length > 0,
              let style = (text.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle)?.mutableCopy() as? NSMutableParagraphStyle
        else { return text }
        style.alignment = alignment == .center ? .center : .right
        text.addAttribute(.paragraphStyle, value: style, range: NSRange(location: 0, length: text.length))
        return text
    }
}
#endif

/// The text of a table cell with its formulas set. A cell without formulas is the text it always was.
struct NativeInlineMathCellText: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    let source: String
    let spans: [MarkdownInlineSpan]?
    /// What the spans have beyond their kind: bold struck text, code in a link.
    var styles: MarkdownSpanStyles = [:]
    let fontSize: CGFloat
    var isHeader = false
    let width: CGFloat
    let canOpenFeedFile: Bool

    var body: some View {
        let parsed = spans ?? RustRichMarkdownBridge.parseInlineSpansCached(source)
        if NativeInlineMath.isSet(in: parsed) {
            #if canImport(UIKit)
            if staticRendering {
                swiftUIText(parsed)
            } else {
                NativeInlineMathProse(
                    spans: parsed, styles: styles, font: ThreadSelectableFontSpec(size: fontSize, bold: false, isSemibold: isHeader),
                    baseColor: palette.foreground.color, inlineCodeBackground: ThreadRNFeedStyle.mdCodeBg(for: palette).color,
                    canOpenFeedFile: canOpenFeedFile
                )
            }
            #else
            swiftUIText(parsed)
            #endif
        } else if let spans {
            swiftUIText(spans)
        } else {
            Text(ThreadInlineMarkdownRenderer.attributedString(
                for: source, palette: palette, baseFont: font, baseColor: palette.foreground.color, canOpenFeedFile: canOpenFeedFile
            ))
        }
    }

    private var font: Font { .system(size: fontSize, weight: isHeader ? .semibold : .regular) }

    private func swiftUIText(_ spans: [MarkdownInlineSpan]) -> Text {
        guard !styles.isEmpty else { return text(spans) }
        return spans.enumerated().reduce(Text(verbatim: "")) { cell, item in
            guard let style = styles[item.offset], style != 0 else { return cell + text([item.element]) }
            let plain = ThreadInlineMarkdownRenderer.attributedString(
                from: [item.element], palette: palette, baseFont: font, baseColor: palette.foreground.color, canOpenFeedFile: canOpenFeedFile
            )
            return cell + Text(MarkdownTableCellStyles.applying(style, to: plain, span: item.element, font: font, palette: palette))
        }
    }

    private func text(_ spans: [MarkdownInlineSpan]) -> Text {
        ThreadInlineMarkdownRenderer.text(
            from: spans, palette: palette, baseFont: font, baseSize: fontSize, baseColor: palette.foreground.color,
            maximumWidth: width, canOpenFeedFile: canOpenFeedFile
        )
    }
}
