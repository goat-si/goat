import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

extension NSAttributedString.Key {
    /// The fill of a mark over a range (GoatMarkLook.attribute). The text view draws it behind the text.
    static let goatMark = NSAttributedString.Key("GoatMobileiOS.InlineMark")
}

extension GoatMarkLook {
    /// A string, since the system may archive the text it copies or drags, and fails on a value it cannot encode.
    var attribute: String { "\(shape.rawValue) \(color.red) \(color.green) \(color.blue)" }

    static func fill(_ attribute: String) -> (shape: GoatMarkTheme.Shape, color: GoatHexColor)? {
        let words = attribute.split(separator: " ")
        guard words.count == 4, let shape = GoatMarkTheme.Shape(rawValue: String(words[0])),
              let red = UInt8(words[1]), let green = UInt8(words[2]), let blue = UInt8(words[3]) else { return nil }
        return (shape, GoatHexColor(red: red, green: green, blue: blue))
    }
}

extension InlineMark {
    /// What VoiceOver can say about the marked words. A plain key point needs no word of its own.
    var spokenLabel: String? {
        let locale = GoatL10n.activeLocale
        switch tone {
        case .good: return GoatL10n.sourceText("Good", ko: "좋음", locale: locale)
        case .warn: return GoatL10n.sourceText("Warning", ko: "경고", locale: locale)
        case .danger: return GoatL10n.sourceText("Danger", ko: "위험", locale: locale)
        case .neutral: return rank == 1 ? GoatL10n.sourceText("Important", ko: "중요", locale: locale) : nil
        }
    }

    /// SwiftUI text has no shapes behind it, so a fill is a plain background there. Code and chips keep their own.
    func applied(to text: AttributedString, palette: GoatColorPalette) -> AttributedString {
        var text = text
        if let spokenLabel { text.accessibilityTextCustom = [spokenLabel] }
        guard let look = palette.look(of: self) else { return text }
        guard let ink = look.ink else {
            text.underlineStyle = Text.LineStyle(pattern: .solid, color: look.color.color)
            return text
        }
        for range in text.runs.filter({ $0.backgroundColor == nil }).map(\.range) {
            text[range].backgroundColor = look.color.color
            text[range].foregroundColor = ink.color
        }
        return text
    }

    /// Marks a range of a text view's string. Only the feed's own text view draws shapes; others get a plain background.
    func apply(to text: NSMutableAttributedString, range: NSRange, palette: GoatColorPalette, drawsShapes: Bool = true) {
        guard range.length > 0 else { return }
        #if canImport(UIKit)
        if let spokenLabel { text.addAttribute(.accessibilityTextCustom, value: [spokenLabel], range: range) }
        #endif
        guard let look = palette.look(of: self) else { return }
        let color = ThreadMarkdownPlatformColor(look.color.color)
        guard let ink = look.ink else {
            let line: NSUnderlineStyle = look.lineWidth > 1 ? .thick : .single
            text.addAttributes([.underlineStyle: line.rawValue, .underlineColor: color], range: range)
            return
        }
        text.addAttribute(.goatMark, value: look.attribute, range: range)
        var plain: [NSRange] = []
        text.enumerateAttribute(.backgroundColor, in: range) { if $0 == nil { plain.append($1) }; _ = $2 }
        for part in plain {
            text.addAttribute(.foregroundColor, value: ThreadMarkdownPlatformColor(ink.color), range: part)
            #if canImport(UIKit)
            if drawsShapes { continue }
            #endif
            text.addAttribute(.backgroundColor, value: color, range: part)
        }
    }
}

extension NSMutableAttributedString {
    /// Takes the start of a mark that is still being written off the end. Inside code it is text.
    func dropPartialMarkOpener() {
        let length = InlineMarkScanner.partialOpenerLength(string)
        guard length > 0, length <= self.length, attribute(.backgroundColor, at: self.length - 1, effectiveRange: nil) == nil else { return }
        deleteCharacters(in: NSRange(location: self.length - length, length: length))
    }
}

#if canImport(UIKit)
extension GoatSelectableProseUITextView {
    func drawMarks() {
        guard let layout = textLayoutManager, let content = layout.textContentManager, textStorage.length > 0 else { return }
        let whole = NSRange(location: 0, length: textStorage.length)
        textStorage.enumerateAttribute(.goatMark, in: whole) { value, range, _ in
            guard let fill = (value as? String).flatMap(GoatMarkLook.fill),
                  let start = content.location(content.documentRange.location, offsetBy: range.location),
                  let end = content.location(start, offsetBy: range.length),
                  let textRange = NSTextRange(location: start, end: end) else { return }
            let font = textStorage.attribute(.font, at: range.location, effectiveRange: nil) as? UIFont ?? .systemFont(ofSize: 16)
            UIColor(fill.color.color).setFill()
            var lines: [NSTextRange] = []
            layout.enumerateTextSegments(in: textRange, type: .standard, options: []) { segment, _, _, _ in
                if let segment { lines.append(segment) }
                return true
            }
            let string = textStorage.string as NSString
            for line in lines {
                // The spaces a line wraps at are not filled, on whichever side they are.
                let first = content.offset(from: content.documentRange.location, to: line.location)
                var last = content.offset(from: content.documentRange.location, to: line.endLocation)
                if last < NSMaxRange(range) { while last > first, string.character(at: last - 1) == 0x20 { last -= 1 } }
                guard last > first, let stop = content.location(content.documentRange.location, offsetBy: last),
                      let words = NSTextRange(location: line.location, end: stop) else { continue }
                layout.enumerateTextSegments(in: words, type: .standard, options: []) { _, frame, baseline, _ in
                    // The segment is as high as its line with the space below it. The mark is as high as the letters.
                    let letters = CGRect(
                        x: frame.minX, y: frame.minY + baseline - font.ascender, width: frame.width, height: font.ascender - font.descender
                    )
                    if letters.width > 0 { Self.path(fill.shape, around: letters).fill() }
                    return true
                }
            }
        }
    }

    private static func path(_ shape: GoatMarkTheme.Shape, around letters: CGRect) -> UIBezierPath {
        // Half a point to the sides, which is the room between two letters: more would run under the comma after the mark.
        switch shape {
        // A fill across the line would run under words that are not marked, and a bar at one side is ruled out (DESIGN.md INV-02).
        case .band: UIBezierPath(rect: letters.insetBy(dx: -0.5, dy: -2))
        case .plate: UIBezierPath(roundedRect: letters.insetBy(dx: -0.5, dy: 0), cornerRadius: 4)
        // A rounder corner would cut into the foot of a "p".
        case .pill: UIBezierPath(roundedRect: letters.insetBy(dx: -0.5, dy: 0), cornerRadius: 6)
        case .highlighter, .underline, .none: UIBezierPath(roundedRect: letters, cornerRadius: 2)
        }
    }
}
#endif
