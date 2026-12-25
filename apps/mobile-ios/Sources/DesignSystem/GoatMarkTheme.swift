import Foundation
import SwiftUI

protocol GoatMarkColorKey {
    /// 0 to 3.
    var slot: Int { get }
}

/// Ranks count from 1.
extension Int: GoatMarkColorKey { var slot: Int { self - 1 } }
extension InlineMark.Tone: GoatMarkColorKey { var slot: Int { Int(rawValue) } }

/// The colors of the ranks or the tones, without a dictionary. Every view reads the palette, and SwiftUI tells at once that two are the same
/// only while they are plain bytes. With a dictionary in it, each piece of a reply built all messages on screen again in the first chat
/// that the app opened.
struct GoatMarkColors<Key: GoatMarkColorKey>: Hashable, Sendable, ExpressibleByDictionaryLiteral {
    private var first: GoatHexColor?
    private var second: GoatHexColor?
    private var third: GoatHexColor?
    private var fourth: GoatHexColor?

    init(dictionaryLiteral elements: (Key, GoatHexColor)...) {
        for (key, color) in elements { self[key] = color }
    }

    subscript(key: Key) -> GoatHexColor? {
        get {
            switch key.slot {
            case 0: first
            case 1: second
            case 2: third
            case 3: fourth
            default: nil
            }
        }
        set {
            switch key.slot {
            case 0: first = newValue
            case 1: second = newValue
            case 2: third = newValue
            case 3: fourth = newValue
            default: break
            }
        }
    }
}

/// How marks (InlineMark) are drawn: the `marks` tokens of the computer's theme (Android GoatMarkTheme.kt). Without them, which
/// is `plain`, marks read as plain text.
public struct GoatMarkTheme: Hashable, Sendable {
    public enum Shape: String, Sendable {
        case highlighter, plate, band, underline, pill, none
    }

    /// How many ranks are drawn. The others read as plain text.
    public enum Intensity: String, Sendable {
        case off, low, medium, high

        var lastRank: Int {
            switch self {
            case .off: 0
            case .low: 1
            case .medium: 2
            case .high: 3
            }
        }
    }

    var shape = Shape.highlighter
    var intensity = Intensity.low
    var ranks: GoatMarkColors<Int> = [:]
    var tones: GoatMarkColors<InlineMark.Tone> = [:]

    public static let plain = GoatMarkTheme(shape: .none)

    static func stockColor(_ tone: InlineMark.Tone, isDark: Bool) -> GoatHexColor {
        switch tone {
        case .neutral: GoatHexColor(hex: isDark ? 0xFBBF24 : 0xB45309)
        case .good: GoatHexColor(hex: isDark ? 0x4ADE80 : 0x15803D)
        case .warn: GoatHexColor(hex: isDark ? 0xFB923C : 0xC2410C)
        case .danger: GoatHexColor(hex: isDark ? 0xF87171 : 0xB91C1C)
        }
    }

    /// The tokens of an environment theme, with those of the appearance's variant over them. Every value that is missing,
    /// unknown or of another type falls back by itself. Nil when the theme has none.
    static func decode(theme: [String: Any]?, isDark: Bool, over surface: GoatHexColor) -> GoatMarkTheme? {
        let variant = (theme?["variants"] as? [String: Any])?[isDark ? "dark" : "light"] as? [String: Any]
        let layers = [theme?["marks"], variant?["marks"]].compactMap { $0 as? [String: Any] }
        guard !layers.isEmpty else { return nil }
        func word(_ value: Any?) -> String? { (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        func color(_ value: Any) -> GoatHexColor? { (value as? String).flatMap { HostThemeColors.color($0, over: surface) } }
        var marks = GoatMarkTheme()
        for layer in layers {
            if let shape = word(layer["shape"]).flatMap(Shape.init(rawValue:)) { marks.shape = shape }
            if let intensity = word(layer["intensity"]).flatMap(Intensity.init(rawValue:)) { marks.intensity = intensity }
            for (key, value) in layer["ranks"] as? [String: Any] ?? [:] {
                if let rank = Int(key), (1...3).contains(rank), let color = color(value) { marks.ranks[rank] = color }
            }
            for (key, value) in layer["tones"] as? [String: Any] ?? [:] {
                if let tone = InlineMark.Tone(name: key), let color = color(value) { marks.tones[tone] = color }
            }
        }
        return marks
    }
}

/// One mark as drawn on a palette: rank 1 in the theme's shape, the ranks below it as lines, so they never outshine it.
struct GoatMarkLook: Hashable, Sendable {
    let shape: GoatMarkTheme.Shape
    let color: GoatHexColor
    /// The color of the words on a fill. Nil leaves them as they are.
    let ink: GoatHexColor?
    /// 1 to 3 for a line, 0 for a fill.
    let lineWidth: Int
    let isBold: Bool
}

/// Everything of a palette that a mark's look depends on and text caches do not name already.
struct GoatMarkKey: Hashable, Sendable {
    let marks: GoatMarkTheme
    let surfaces: [GoatHexColor]
    /// The text carries what VoiceOver says for a mark.
    let language: String

    init(_ palette: GoatColorPalette) {
        marks = palette.marks
        surfaces = [palette.screen, palette.card, palette.rowSelected]
        language = GoatL10n.activeLocale.identifier
    }
}

extension GoatColorPalette {
    private static let minimumLineContrast = 3.0
    private static let minimumInkContrast = 4.5
    private static let darkInk = GoatHexColor(hex: 0x111111)
    private static let lightInk = GoatHexColor(hex: 0xFFFFFF)

    func drawingMarks(_ marks: GoatMarkTheme) -> GoatColorPalette {
        var palette = self
        palette.marks = marks
        return palette
    }

    /// Nil when the mark reads as plain text.
    func look(of mark: InlineMark) -> GoatMarkLook? {
        guard marks.shape != .none, mark.rank <= marks.intensity.lastRank else { return nil }
        let stock = GoatMarkTheme.stockColor(mark.tone, isDark: ThreadRNFeedStyle.isDark(self))
        // A tone says more than a rank, so its color wins over the color of the rank.
        let wanted = (mark.tone == .neutral ? marks.ranks[mark.rank] : nil) ?? marks.tones[mark.tone] ?? stock
        if mark.rank == 1, marks.shape != .underline {
            let isDarkBetter = Self.darkInk.contrastRatio(against: wanted) > Self.lightInk.contrastRatio(against: wanted)
            var ink = isDarkBetter ? Self.darkInk : Self.lightInk
            // A mid gray leaves both inks just short of readable. Black is not.
            if ink.contrastRatio(against: wanted) < Self.minimumInkContrast { ink = GoatHexColor(hex: 0x000000) }
            return GoatMarkLook(shape: marks.shape, color: wanted, ink: ink, lineWidth: 0, isBold: true)
        }
        // Replies also sit on the feed's own canvas, in quotes and in user bubbles.
        let surfaces = [
            screen, card, groupedCard, rowSelected, ThreadRNFeedStyle.threadCanvas(for: self),
            ThreadRNFeedStyle.userBubble(for: self), ThreadRNFeedStyle.blockquoteBg(for: self),
        ]
        let line = [wanted, stock].first { color in
            surfaces.allSatisfy { color.contrastRatio(against: $0) >= Self.minimumLineContrast }
        }
        return GoatMarkLook(shape: .underline, color: line ?? foreground, ink: nil, lineWidth: 4 - mark.rank, isBold: mark.rank < 3)
    }
}
