import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// A display formula ("$$...$$" or "\[...\]") set as mathematics, as Android NativeMathBlock.kt does. It follows the system
/// text size and Settings > Appearance > Text size. A formula outside the supported LaTeX shows its source instead.
struct NativeMathBlockView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.locale) private var locale
    let latex: String
    var isMuted = false
    var insideBorderedSurface = false

    /// Size of a formula at the default text size, 2 pt over body text.
    static let designSize: CGFloat = 18

    var body: some View {
        let size = GoatReadingPreferences.shared.metrics(for: dynamicTypeSize).pointSize(Self.designSize)
        if let formula = NativeMathFormula.cached(latex, size: size) {
            let canvas = NativeMathCanvas(formula: formula, ink: isMuted ? palette.foregroundMuted.color : palette.foreground.color)
                .padding(.horizontal, 4)
                .padding(.vertical, 8)
            // A formula that fits is centered; a wider one scrolls sideways.
            ViewThatFits(in: .horizontal) {
                canvas
                ScrollView(.horizontal, showsIndicators: false) { canvas }
            }
            .frame(maxWidth: .infinity)
            .contentShape(Rectangle())
            .contextMenu {
                Button(GoatL10n.string(.actionCopy, locale: effectiveLocale), systemImage: "doc.on.doc", action: copySource)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityAddTraits(.isStaticText)
            .accessibilityLabel(Self.label(formula.source, locale: effectiveLocale))
        } else {
            NativeMathSourceView(latex: latex, insideBorderedSurface: insideBorderedSurface)
        }
    }

    nonisolated static func label(_ source: String, locale: Locale) -> String {
        GoatL10n.sourceText("Math expression: \(source)", ko: "수식: \(source)", locale: locale)
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func copySource() {
        #if canImport(UIKit)
        UIPasteboard.general.string = latex
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(latex, forType: .string)
        #endif
    }
}

/// A formula laid out at one size.
final class NativeMathFormula: Sendable {
    let source: String
    let box: NativeMathBox

    private init(source: String, box: NativeMathBox) {
        self.source = source
        self.box = box
    }

    /// Wider than this, a canvas draws its glyphs on top of each other.
    static let maximumWidth: CGFloat = 16_000

    /// Nil when the formula is outside the supported LaTeX or too wide to draw.
    static func make(_ latex: String, size: CGFloat) -> NativeMathFormula? {
        guard let node = try? NativeMathParser.parse(latex) else { return nil }
        let box = NativeMathLayout.layout(node, size: size)
        guard box.width > 0, box.width <= maximumWidth, box.height > 0, !box.drawings.isEmpty else { return nil }
        return NativeMathFormula(source: latex.trimmingCharacters(in: .whitespacesAndNewlines), box: box)
    }

    private final class Entry {
        let formula: NativeMathFormula?
        init(_ formula: NativeMathFormula?) { self.formula = formula }
    }

    @MainActor private static let cache: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 64
        return cache
    }()

    /// The feed evaluates a block again whenever its message changes, so a formula is laid out once per size.
    @MainActor static func cached(_ latex: String, size: CGFloat) -> NativeMathFormula? {
        let key = "\(size)|\(latex)" as NSString
        if let entry = cache.object(forKey: key) { return entry.formula }
        let formula = make(latex, size: size)
        cache.setObject(Entry(formula), forKey: key)
        return formula
    }
}

struct NativeMathCanvas: View {
    let formula: NativeMathFormula
    let ink: Color
    /// Room for strokes and slanted letters that reach past the box.
    private static let margin: CGFloat = 3

    var body: some View {
        let box = formula.box
        Canvas { context, _ in
            let color = ink.resolve(in: context.environment).cgColor
            context.withCGContext { cgContext in
                cgContext.translateBy(x: Self.margin, y: Self.margin + box.ascent)
                Self.draw(box, in: cgContext, color: color)
            }
        }
        .frame(width: ceil(box.width + Self.margin * 2), height: ceil(box.height + Self.margin * 2))
    }

    /// Draws a box with its baseline at the origin of a context whose y grows downwards.
    nonisolated static func draw(_ box: NativeMathBox, in context: CGContext, color: CGColor) {
        context.setStrokeColor(color)
        context.setFillColor(color)
        context.setLineCap(.round)
        context.setLineJoin(.round)
        for drawing in box.drawings {
            switch drawing {
            case .text(let text, let style, let size, let x, let baseline):
                context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
                context.textPosition = CGPoint(x: x, y: baseline)
                CTLineDraw(NativeMathFont.line(text, size: size, style: style, color: color), context)
            case .rule(let rect):
                context.fill(rect)
            case .radical(let rect, let hook, let stroke):
                context.setLineWidth(stroke)
                context.addPath(radical(in: rect, hook: hook, stroke: stroke))
                context.strokePath()
            case .delimiter(let kind, let rect, let stroke):
                context.setLineWidth(stroke)
                context.addPath(delimiter(kind, in: rect))
                context.strokePath()
            case .brace(let rect, let isOver, let stroke):
                context.setLineWidth(stroke)
                context.addPath(brace(isOver: isOver, in: rect))
                context.strokePath()
            }
        }
    }

    /// The upright brace turned on its side: a left one opens downwards over its body, a right one upwards under it.
    private nonisolated static func brace(isOver: Bool, in rect: CGRect) -> CGPath {
        let upright = delimiter(isOver ? .leftBrace : .rightBrace, in: CGRect(x: rect.minY, y: rect.minX, width: rect.height, height: rect.width))
        var turn = CGAffineTransform(a: 0, b: 1, c: 1, d: 0, tx: 0, ty: 0)
        return upright.copy(using: &turn) ?? upright
    }

    private nonisolated static func radical(in rect: CGRect, hook: CGFloat, stroke: CGFloat) -> CGPath {
        let path = CGMutablePath()
        let top = rect.minY + stroke / 2
        path.move(to: CGPoint(x: rect.minX, y: rect.minY + rect.height * 0.62))
        path.addLine(to: CGPoint(x: rect.minX + hook * 0.25, y: rect.minY + rect.height * 0.54))
        path.addLine(to: CGPoint(x: rect.minX + hook * 0.55, y: rect.maxY - stroke / 2))
        path.addLine(to: CGPoint(x: rect.minX + hook, y: top))
        path.addLine(to: CGPoint(x: rect.maxX, y: top))
        return path
    }

    nonisolated static func delimiter(_ kind: NativeMathDelimiter, in rect: CGRect) -> CGPath {
        let path = CGMutablePath()
        /// A point at fractions of the width and height.
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: rect.minX + rect.width * x, y: rect.minY + rect.height * y) }
        func polyline(_ points: CGPoint...) { path.addLines(between: points) }
        switch kind {
        case .none:
            break
        case .leftParen:
            path.move(to: point(0.85, 0))
            path.addQuadCurve(to: point(0.85, 1), control: point(-0.35, 0.5))
        case .rightParen:
            path.move(to: point(0.15, 0))
            path.addQuadCurve(to: point(0.15, 1), control: point(1.35, 0.5))
        case .leftBracket: polyline(point(0.85, 0), point(0.25, 0), point(0.25, 1), point(0.85, 1))
        case .rightBracket: polyline(point(0.15, 0), point(0.75, 0), point(0.75, 1), point(0.15, 1))
        case .leftBrace:
            path.move(to: point(0.85, 0))
            path.addCurve(to: point(0.12, 0.5), control1: point(0.2, 0), control2: point(0.75, 0.5))
            path.addCurve(to: point(0.85, 1), control1: point(0.75, 0.5), control2: point(0.2, 1))
        case .rightBrace:
            path.move(to: point(0.15, 0))
            path.addCurve(to: point(0.88, 0.5), control1: point(0.8, 0), control2: point(0.25, 0.5))
            path.addCurve(to: point(0.15, 1), control1: point(0.25, 0.5), control2: point(0.8, 1))
        case .pipe: polyline(point(0.5, 0), point(0.5, 1))
        case .doublePipe:
            polyline(point(0.3, 0), point(0.3, 1))
            polyline(point(0.7, 0), point(0.7, 1))
        case .leftFloor: polyline(point(0.25, 0), point(0.25, 1), point(0.85, 1))
        case .rightFloor: polyline(point(0.75, 0), point(0.75, 1), point(0.15, 1))
        case .leftCeil: polyline(point(0.85, 0), point(0.25, 0), point(0.25, 1))
        case .rightCeil: polyline(point(0.15, 0), point(0.75, 0), point(0.75, 1))
        case .leftAngle: polyline(point(0.85, 0), point(0.15, 0.5), point(0.85, 1))
        case .rightAngle: polyline(point(0.15, 0), point(0.85, 0.5), point(0.15, 1))
        }
        return path
    }
}

/// The LaTeX source of a formula that cannot be set.
struct NativeMathSourceView: View {
    @Environment(\.goatPalette) private var palette
    let latex: String
    let insideBorderedSurface: Bool

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Text(latex)
                .goatScaledFont(size: ThreadRNFeedStyle.codeDesignSize, design: .monospaced)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(insideBorderedSurface ? palette.screen.color : palette.recessedTray.color)
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}
