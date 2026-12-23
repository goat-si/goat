import CoreText
import Foundation
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Size of one run of text. Ascent and descent are those of its ink, both measured away from the baseline.
struct NativeMathMetrics: Equatable, Sendable {
    var width: CGFloat
    var ascent: CGFloat
    var descent: CGFloat
}

/// One thing to draw. Coordinates are relative to the left end of the formula's baseline, with y growing downwards.
enum NativeMathDrawing: Equatable, Sendable {
    case text(String, NativeMathTextStyle, size: CGFloat, x: CGFloat, baseline: CGFloat)
    case rule(CGRect)
    case radical(CGRect, hook: CGFloat, stroke: CGFloat)
    case delimiter(NativeMathDelimiter, CGRect, stroke: CGFloat)
    /// A brace lying over or under its body.
    case brace(CGRect, isOver: Bool, stroke: CGFloat)

    func moved(_ dx: CGFloat, _ dy: CGFloat) -> NativeMathDrawing {
        switch self {
        case .text(let text, let style, let size, let x, let baseline):
            .text(text, style, size: size, x: x + dx, baseline: baseline + dy)
        case .rule(let rect): .rule(rect.offsetBy(dx: dx, dy: dy))
        case .radical(let rect, let hook, let stroke): .radical(rect.offsetBy(dx: dx, dy: dy), hook: hook, stroke: stroke)
        case .delimiter(let kind, let rect, let stroke): .delimiter(kind, rect.offsetBy(dx: dx, dy: dy), stroke: stroke)
        case .brace(let rect, let isOver, let stroke): .brace(rect.offsetBy(dx: dx, dy: dy), isOver: isOver, stroke: stroke)
        }
    }
}

struct NativeMathBox: Equatable, Sendable {
    var width: CGFloat = 0
    var ascent: CGFloat = 0
    var descent: CGFloat = 0
    var drawings: [NativeMathDrawing] = []

    var height: CGFloat { ascent + descent }

    /// Places another box with its baseline moved by dy, growing this box to hold it.
    mutating func place(_ box: NativeMathBox, x: CGFloat, dy: CGFloat = 0) {
        drawings += box.drawings.map { $0.moved(x, dy) }
        ascent = max(ascent, box.ascent - dy)
        descent = max(descent, box.descent + dy)
        width = max(width, x + box.width)
    }
}

/// Lays a formula out from the metrics of its glyphs. The proportions follow Android MathLayoutEngine.kt. Boxes hold the
/// ink of their glyphs, so scripts and fractions sit as close as TeX sets them.
struct NativeMathLayout {
    typealias Measure = (String, CGFloat, NativeMathTextStyle) -> NativeMathMetrics

    private let measure: Measure
    private let minimumSize: CGFloat
    /// False inside a line of text, where limits stand beside their operator and fractions and operators are smaller.
    private let display: Bool

    static func layout(
        _ node: NativeMathNode, size: CGFloat, display: Bool = true, measure: @escaping Measure = NativeMathFont.metrics
    ) -> NativeMathBox {
        NativeMathLayout(measure: measure, minimumSize: max(8, size * 0.56), display: display).box(node, size: size, depth: 0)
    }

    /// A formula in a line of text. One wider than the given width is cut after its outer relations and binary operators,
    /// where TeX lets a line end, so that the text around it can wrap.
    static func inlinePieces(
        _ node: NativeMathNode, size: CGFloat, unbrokenWidth: CGFloat, measure: @escaping Measure = NativeMathFont.metrics
    ) -> [NativeMathBox] {
        let layout = NativeMathLayout(measure: measure, minimumSize: max(8, size * 0.56), display: false)
        let whole = layout.box(node, size: size, depth: 0)
        guard whole.width > unbrokenWidth, case .row(let items) = node else { return [whole] }
        var pieces = layout.rowPieces(items, size: size, depth: 0, breaks: true)
        // Space after the last operator, as in "a = {}", is no piece of its own.
        if pieces.count > 1, let last = pieces.last, last.drawings.isEmpty {
            pieces.removeLast()
            pieces[pieces.count - 1].width += last.width
        }
        return pieces
    }

    /// The height of a fraction bar, which operators and tall delimiters are centered on.
    static func axis(_ size: CGFloat) -> CGFloat { size * 0.26 }

    static func rule(_ size: CGFloat) -> CGFloat { max(1, size * 0.055) }

    private func box(_ node: NativeMathNode, size: CGFloat, depth: Int) -> NativeMathBox {
        switch node {
        case .run(let text, let style, let role):
            run(text, style, role, size: size)
        case .space(let em):
            NativeMathBox(width: em * size)
        case .row(let items):
            row(items, size: size, depth: depth)
        case .fraction(let numerator, let denominator):
            fraction(numerator, denominator, size: size, depth: depth)
        case .root(let body, let index):
            root(body, index: index, size: size, depth: depth)
        case .script(let base, let sub, let sup, let placement):
            script(
                base, sub: sub, sup: sup, stacked: placement == .stacked || (placement == .limits && display), size: size, depth: depth
            )
        case .delimited(let left, let right, let body):
            delimited(box(body, size: size, depth: depth), left: left, right: right, size: size)
        case .accent(let accent, let body):
            accented(accent, body, size: size, depth: depth)
        case .matrix(let kind, let rows):
            matrix(kind, rows, size: size, depth: depth)
        case .binomial(let top, let bottom):
            delimited(
                fraction(top, bottom, size: size, depth: depth, hasBar: false), left: .leftParen, right: .rightParen, size: size
            )
        case .boxed(let body):
            boxed(box(body, size: size, depth: depth + 1), size: size)
        case .brace(let body, let isOver):
            braced(box(body, size: size, depth: depth + 1), isOver: isOver, size: size)
        }
    }

    private func run(_ text: String, _ style: NativeMathTextStyle, _ role: NativeMathNode.Role, size: CGFloat) -> NativeMathBox {
        let scale: CGFloat = switch role {
        case .big: display ? 1.35 : 1.1
        case .integral: display ? 1.7 : 1.3
        default: 1
        }
        let metrics = measure(text, size * scale, style)
        guard scale > 1 else {
            // Letters share a cap height, so "x" and "h" leave the same room above them.
            return NativeMathBox(
                width: metrics.width, ascent: max(metrics.ascent, size * 0.66), descent: max(metrics.descent, 0),
                drawings: [.text(text, style, size: size, x: 0, baseline: 0)]
            )
        }
        // A large operator is centered on the axis.
        let half = (metrics.ascent + metrics.descent) / 2
        let baseline = (metrics.ascent - metrics.descent) / 2 - Self.axis(size)
        return NativeMathBox(
            width: metrics.width, ascent: half + Self.axis(size), descent: max(0, half - Self.axis(size)),
            drawings: [.text(text, style, size: size * scale, x: 0, baseline: baseline)]
        )
    }

    // MARK: Rows

    private func row(_ items: [NativeMathNode], size: CGFloat, depth: Int) -> NativeMathBox {
        rowPieces(items, size: size, depth: depth, breaks: false)[0]
    }

    private func rowPieces(_ items: [NativeMathNode], size: CGFloat, depth: Int, breaks: Bool) -> [NativeMathBox] {
        var pieces: [NativeMathBox] = []
        var result = NativeMathBox()
        var x: CGFloat = 0
        for (index, item) in items.enumerated() {
            let previous = index > 0 ? items[index - 1] : nil
            let hasNext = index < items.count - 1
            // A sign that opens a row or follows an operator or a bracket is unary and gets no space.
            let isBinary = Self.isSpaced(item) && previous.map { !Self.isSpaced($0) && !Self.isOpenBracket($0) } == true
            if isBinary { x += size * 0.22 }
            let box = box(item, size: size, depth: depth)
            result.place(box, x: x)
            x = max(0, x + box.width)
            guard hasNext else { break }
            if isBinary || (index == 0 && Self.isRelation(item)) {
                x += size * 0.22
            } else if case .run(let text, _, _) = item, text == "," || text == ";" {
                x += size * 0.14
            } else if Self.isOperatorName(item), !Self.opensGroup(items[index + 1]) {
                x += size * 0.17
            }
            if breaks, isBinary {
                // Half of the space after the operator goes to each side of the cut.
                result.width = x - size * 0.11
                pieces.append(result)
                result = NativeMathBox()
                x = size * 0.11
            }
        }
        result.width = max(0, x)
        return pieces + [result]
    }

    private static func isSpaced(_ node: NativeMathNode) -> Bool {
        switch node {
        case .run(_, _, .spaced): true
        // "\overset{!}{=}" is still a relation.
        case .script(let base, _, _, .stacked): isSpaced(base)
        default: false
        }
    }

    /// A relation opens a row in "a &= b", where it keeps its space; a sign there is unary.
    private static func isRelation(_ node: NativeMathNode) -> Bool {
        switch node {
        case .run(let text, _, .spaced): !["\u{2212}", "+", "\u{00B1}", "\u{2213}"].contains(text)
        case .script(let base, _, _, .stacked): isRelation(base)
        default: false
        }
    }

    private static func isOpenBracket(_ node: NativeMathNode) -> Bool {
        if case .run(let text, _, _) = node { text == "(" || text == "[" } else { false }
    }

    private static func opensGroup(_ node: NativeMathNode) -> Bool {
        if case .delimited = node { true } else { isOpenBracket(node) }
    }

    /// Sums, integrals and named functions, with or without scripts, keep a thin space before what they act on.
    private static func isOperatorName(_ node: NativeMathNode) -> Bool {
        switch node {
        case .run(_, _, .big), .run(_, _, .integral), .run(_, _, .function), .run(_, _, .limitFunction): true
        case .script(let base, _, _, _): isOperatorName(base)
        default: false
        }
    }

    // MARK: Fractions and roots

    private func fraction(
        _ numerator: NativeMathNode, _ denominator: NativeMathNode, size: CGFloat, depth: Int, hasBar: Bool = true
    ) -> NativeMathBox {
        let childSize = max(minimumSize, size * (depth > 0 ? 0.76 : display ? 0.9 : 0.74))
        let top = box(numerator, size: childSize, depth: depth + 1)
        let bottom = box(denominator, size: childSize, depth: depth + 1)
        let stroke = Self.rule(size)
        let gap = size * 0.18
        let width = max(top.width, bottom.width) + size * 0.24
        let bar = -Self.axis(size)
        var result = NativeMathBox(width: width)
        result.place(top, x: (width - top.width) / 2, dy: bar - stroke / 2 - gap - top.descent)
        result.place(bottom, x: (width - bottom.width) / 2, dy: bar + stroke / 2 + gap + bottom.ascent)
        if hasBar {
            result.drawings.append(.rule(CGRect(x: size * 0.05, y: bar - stroke / 2, width: width - size * 0.1, height: stroke)))
        }
        return result
    }

    // MARK: Boxes and braces

    private func boxed(_ body: NativeMathBox, size: CGFloat) -> NativeMathBox {
        let stroke = Self.rule(size)
        let edge = size * 0.2 + stroke
        var result = NativeMathBox()
        result.place(body, x: edge)
        result.width = body.width + edge * 2
        result.ascent = body.ascent + edge
        result.descent = body.descent + edge
        let frame = CGRect(x: 0, y: -result.ascent, width: result.width, height: result.height)
        result.drawings += [
            .rule(CGRect(x: frame.minX, y: frame.minY, width: frame.width, height: stroke)),
            .rule(CGRect(x: frame.minX, y: frame.maxY - stroke, width: frame.width, height: stroke)),
            .rule(CGRect(x: frame.minX, y: frame.minY, width: stroke, height: frame.height)),
            .rule(CGRect(x: frame.maxX - stroke, y: frame.minY, width: stroke, height: frame.height)),
        ]
        return result
    }

    private func braced(_ body: NativeMathBox, isOver: Bool, size: CGFloat) -> NativeMathBox {
        let gap = size * 0.08, height = size * 0.3
        var result = body
        let y = isOver ? -body.ascent - gap - height : body.descent + gap
        result.drawings.append(.brace(CGRect(x: 0, y: y, width: body.width, height: height), isOver: isOver, stroke: Self.rule(size)))
        if isOver { result.ascent += gap + height } else { result.descent += gap + height }
        return result
    }

    private func root(_ body: NativeMathNode, index: NativeMathNode?, size: CGFloat, depth: Int) -> NativeMathBox {
        let content = box(body, size: size, depth: depth + 1)
        let stroke = Self.rule(size)
        let hook = size * 0.56
        let clearance = size * 0.14 + stroke
        let ascent = content.ascent + clearance
        let descent = content.descent + size * 0.04
        var result = NativeMathBox()
        var x: CGFloat = 0
        if let index {
            let indexBox = box(index, size: max(minimumSize, size * 0.58), depth: depth + 1)
            // The index ends over the hook, its foot just above the middle of the sign.
            x = max(0, indexBox.width - hook * 0.45)
            let foot = -ascent + (ascent + descent) * 0.46
            result.place(indexBox, x: max(0, hook * 0.45 - indexBox.width), dy: foot - indexBox.descent)
        }
        let bodyX = x + hook + size * 0.06
        result.place(content, x: bodyX)
        result.ascent = max(result.ascent, ascent)
        result.descent = max(result.descent, descent)
        result.width = bodyX + content.width + size * 0.1
        result.drawings.append(.radical(
            CGRect(x: x, y: -ascent, width: result.width - size * 0.05 - x, height: ascent + descent), hook: hook, stroke: stroke
        ))
        return result
    }

    // MARK: Scripts

    private func script(
        _ base: NativeMathNode, sub: NativeMathNode?, sup: NativeMathNode?, stacked: Bool, size: CGFloat, depth: Int
    ) -> NativeMathBox {
        let body = box(base, size: size, depth: depth)
        let scriptSize = max(minimumSize, size * 0.7)
        let lower = sub.map { box($0, size: scriptSize, depth: depth + 1) }
        let upper = sup.map { box($0, size: scriptSize, depth: depth + 1) }
        var result = NativeMathBox()

        if stacked {
            let gap = size * 0.12
            let width = max(body.width, lower?.width ?? 0, upper?.width ?? 0)
            result.place(body, x: (width - body.width) / 2)
            if let upper { result.place(upper, x: (width - upper.width) / 2, dy: -body.ascent - gap - upper.descent) }
            if let lower { result.place(lower, x: (width - lower.width) / 2, dy: body.descent + gap + lower.ascent) }
            result.width = width
            return result
        }

        // Scripts of a letter keep fixed heights; those of a taller base follow its corners.
        let isRun = if case .run(_, _, let role) = base { role != .integral && role != .big } else { false }
        var raise = size * 0.38
        var drop = size * 0.18
        // The prime glyph already sits high in its font.
        if case .run(let text, _, _) = sup, text.allSatisfy({ $0 == "\u{2032}" }) { raise = size * 0.14 }
        if !isRun {
            raise = max(raise, body.ascent - scriptSize * 0.4)
            drop = max(drop, body.descent + scriptSize * 0.15)
        }
        if let upper, let lower {
            let overlap = (upper.descent - raise) + size * 0.1 - (drop - lower.ascent)
            if overlap > 0 { raise += overlap / 2; drop += overlap / 2 }
        }
        result.place(body, x: 0)
        let x = body.width + size * 0.04
        if let upper { result.place(upper, x: x, dy: -raise) }
        if let lower { result.place(lower, x: x, dy: drop) }
        return result
    }

    // MARK: Delimiters and accents

    private func delimited(
        _ body: NativeMathBox, left: NativeMathDelimiter, right: NativeMathDelimiter, size: CGFloat
    ) -> NativeMathBox {
        guard left != .none || right != .none else { return body }
        let stroke = Self.rule(size)
        let axis = Self.axis(size)
        let half = max(body.ascent - axis, body.descent + axis, size * 0.5) + size * 0.06
        var result = NativeMathBox(ascent: half + axis, descent: half - axis)
        var x: CGFloat = 0
        func addDelimiter(_ kind: NativeMathDelimiter) {
            let width = Self.width(of: kind) * size
            result.drawings.append(.delimiter(kind, CGRect(x: x, y: -axis - half, width: width, height: half * 2), stroke: stroke))
            x += width
        }
        if left != .none {
            addDelimiter(left)
            x += size * 0.08
        }
        result.place(body, x: x)
        x += body.width
        if right != .none {
            x += size * 0.08
            addDelimiter(right)
        }
        result.width = x
        return result
    }

    private static func width(of delimiter: NativeMathDelimiter) -> CGFloat {
        switch delimiter {
        case .none: 0
        case .pipe: 0.24
        case .doublePipe: 0.4
        case .leftBrace, .rightBrace: 0.42
        default: 0.34
        }
    }

    private func accented(_ accent: NativeMathAccent, _ body: NativeMathNode, size: CGFloat, depth: Int) -> NativeMathBox {
        let content = box(body, size: size, depth: depth)
        // An accent rests on the ink of a single letter and on the box of anything longer.
        let top: CGFloat = if case .run(let text, let style, _) = body { measure(text, size, style).ascent } else { content.ascent }
        let gap = size * 0.1
        var result = content
        guard let glyph = accent.glyph else {
            let stroke = Self.rule(size)
            result.drawings.append(.rule(CGRect(x: 0, y: -top - gap - stroke, width: content.width, height: stroke)))
            result.ascent = max(result.ascent, top + gap + stroke)
            return result
        }
        let glyphSize = max(minimumSize, size * 0.78)
        let metrics = measure(glyph, glyphSize, .upright)
        let width = max(content.width, metrics.width)
        result = NativeMathBox(width: width)
        result.place(content, x: (width - content.width) / 2)
        // The mark's ink floats above its own baseline, so its negative descent is what closes the gap.
        let baseline = -top - gap - metrics.descent
        result.drawings.append(.text(glyph, .upright, size: glyphSize, x: (width - metrics.width) / 2, baseline: baseline))
        result.ascent = max(result.ascent, metrics.ascent - baseline)
        return result
    }

    // MARK: Matrices

    private func matrix(_ kind: NativeMathMatrixKind, _ rows: [[NativeMathNode]], size: CGFloat, depth: Int) -> NativeMathBox {
        let cellSize = max(minimumSize, size * (depth == 0 ? 1 : 0.84))
        let cells = rows.map { $0.map { box($0, size: cellSize, depth: depth + 1) } }
        let columns = cells.map(\.count).max() ?? 0
        let widths = (0..<columns).map { column in cells.map { column < $0.count ? $0[column].width : 0 }.max() ?? 0 }
        // "a &= b" is one equation in two columns, so aligned pairs meet at the sign.
        let isAligned = kind == .aligned && columns > 1
        func gap(after column: Int) -> CGFloat { size * (isAligned && column.isMultiple(of: 2) ? 0.22 : 0.8) }

        var content = NativeMathBox()
        var top: CGFloat = 0
        var placed: [(box: NativeMathBox, x: CGFloat, y: CGFloat)] = []
        for (index, row) in cells.enumerated() {
            let ascent = max(row.map(\.ascent).max() ?? 0, cellSize * 0.75)
            let descent = max(row.map(\.descent).max() ?? 0, cellSize * 0.25)
            var x: CGFloat = 0
            for (column, cell) in row.enumerated() {
                let slack = widths[column] - cell.width
                let shift: CGFloat = if isAligned { column.isMultiple(of: 2) ? slack : 0 } else {
                    kind.alignsColumnsLeft ? 0 : slack / 2
                }
                placed.append((cell, x + shift, top + ascent))
                x += widths[column] + gap(after: column)
            }
            top += ascent + descent + (index < cells.count - 1 ? size * 0.24 : 0)
        }
        // The block is centered on the axis.
        let shift = -top / 2 - Self.axis(size)
        for cell in placed { content.place(cell.box, x: cell.x, dy: cell.y + shift) }
        content.width = widths.reduce(0, +) + (0..<max(0, columns - 1)).reduce(0) { $0 + gap(after: $1) }
        content.ascent = max(content.ascent, -shift)
        content.descent = max(content.descent, top + shift)
        return delimited(content, left: kind.left, right: kind.right, size: size)
    }
}

/// The serif system font formulas are set in, and its measurements.
enum NativeMathFont {
    static func font(_ style: NativeMathTextStyle, size: CGFloat) -> CTFont {
        #if canImport(UIKit)
        let isBold = style == .boldUpright || style == .boldItalic
        let base = UIFont.systemFont(ofSize: size, weight: isBold ? .bold : .regular).fontDescriptor
        var descriptor = base.withDesign(design(style)) ?? base
        if style == .italic || style == .boldItalic {
            descriptor = descriptor.withSymbolicTraits(descriptor.symbolicTraits.union(.traitItalic)) ?? descriptor
        }
        return UIFont(descriptor: descriptor, size: size) as CTFont
        #else
        let isBold = style == .boldUpright || style == .boldItalic
        let base = NSFont.systemFont(ofSize: size, weight: isBold ? .bold : .regular).fontDescriptor
        var descriptor = base.withDesign(design(style)) ?? base
        if style == .italic || style == .boldItalic {
            descriptor = descriptor.withSymbolicTraits(descriptor.symbolicTraits.union(.italic))
        }
        return (NSFont(descriptor: descriptor, size: size) ?? NSFont.systemFont(ofSize: size)) as CTFont
        #endif
    }

    #if canImport(UIKit)
    private typealias Design = UIFontDescriptor.SystemDesign
    #else
    private typealias Design = NSFontDescriptor.SystemDesign
    #endif

    private static func design(_ style: NativeMathTextStyle) -> Design {
        switch style {
        case .sans: .default
        case .mono: .monospaced
        default: .serif
        }
    }

    static func line(_ text: String, size: CGFloat, style: NativeMathTextStyle, color: CGColor? = nil) -> CTLine {
        var attributes: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(kCTFontAttributeName as String): font(style, size: size),
        ]
        if let color { attributes[NSAttributedString.Key(kCTForegroundColorAttributeName as String)] = color }
        return CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
    }

    static func metrics(_ text: String, size: CGFloat, style: NativeMathTextStyle) -> NativeMathMetrics {
        let line = line(text, size: size, style: style)
        let width = CTLineGetTypographicBounds(line, nil, nil, nil)
        let ink = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
        guard !ink.isNull, !ink.isEmpty else { return NativeMathMetrics(width: width, ascent: 0, descent: 0) }
        // A slanted last letter may lean past its advance, and what follows must clear it.
        return NativeMathMetrics(width: max(width, ink.maxX), ascent: ink.maxY, descent: -ink.minY)
    }
}
