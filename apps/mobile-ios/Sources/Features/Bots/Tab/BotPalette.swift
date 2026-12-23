import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The bot colors every client shares (crates/goat2-client-core/src/mobile_ui_contracts/bot_colors.rs).
enum BotPalette {
    struct Color: Identifiable, Equatable, Sendable {
        let id: String
        let label: String
        /// #RRGGBB in upper case.
        let hex: String
    }

    /// A stored color, which is a palette name or a hex code, as every client draws it.
    struct Resolved: Equatable, Sendable {
        enum Source: Equatable, Sendable { case palette, custom, fallback }
        let paletteID: String?
        /// #RRGGBB in upper case.
        let hex: String
        /// No color was chosen, so the GOAT head takes the theme's own ink.
        let isNeutral: Bool
        let source: Source
    }

    /// Every named color in picker order.
    static let all: [Color] = {
        #if canImport(GoatClientCore)
        return GoatClientCore.botColorPalette().map { Color(id: $0.id, label: $0.label, hex: $0.hex) }
        #else
        return BotPaletteStandIn.all
        #endif
    }()

    static func resolve(_ stored: String?) -> Resolved {
        #if canImport(GoatClientCore)
        let color = GoatClientCore.resolveBotColor(raw: stored)
        let source: Resolved.Source = switch color.source {
        case .palette: .palette
        case .custom: .custom
        case .fallback: .fallback
        }
        return Resolved(paletteID: color.paletteId, hex: color.hex, isNeutral: color.neutral, source: source)
        #else
        return BotPaletteStandIn.resolve(stored)
        #endif
    }
}

#if !canImport(GoatClientCore)
/// Answers for builds without the shared core, such as swift test on a Mac. Build29SharedCoreTests holds it to the core's own fixture.
enum BotPaletteStandIn {
    static let all: [BotPalette.Color] = [
        ("Zinc", "#18181B"), ("Slate", "#5F6672"), ("Stone", "#8C8279"), ("Clay", "#B4644A"), ("Ember", "#E9782F"), ("Wheat", "#D6A23F"),
        ("Moss", "#5C9A57"), ("Glacier", "#3E9DA0"), ("Goat", "#1B4ED8"), ("Dusk", "#7259D6"), ("Heather", "#BE5A97"),
    ].map { BotPalette.Color(id: $0.0.lowercased(), label: $0.0, hex: $0.1) }

    static func resolve(_ stored: String?) -> BotPalette.Resolved {
        let text = (stored ?? "").trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: "\u{FEFF}")))
        let name = text.lowercased(), custom = hex(text)
        let named = all.first { $0.id == name || $0.hex == custom }
        let hex = named?.hex ?? custom ?? all[0].hex
        return BotPalette.Resolved(
            paletteID: named?.id, hex: hex, isNeutral: name.isEmpty || named?.id == "zinc" || hex == "#0169CC",
            source: named != nil ? .palette : custom != nil ? .custom : .fallback
        )
    }

    private static func hex(_ text: String) -> String? {
        let digits = text.utf8.dropFirst()
        guard text.utf8.first == UInt8(ascii: "#"), digits.count == 3 || digits.count == 6,
              let code = String(digits), code.unicodeScalars.allSatisfy({ $0.isASCII && $0.properties.isASCIIHexDigit }) else { return nil }
        return "#" + (digits.count == 6 ? code : code.map { "\($0)\($0)" }.joined()).uppercased()
    }

    /// FNV-1a over UTF-16, as in derive_bot_face.
    static func derivedFace(_ botID: String) -> (shapeIndex: Int, colorIndex: Int) {
        let hash = botID.utf16.reduce(UInt32(2_166_136_261)) { ($0 ^ UInt32($1)) &* 16_777_619 }
        let shapes = UInt32(BotFacePresets.shapes.count)
        return (Int(hash % shapes), Int((hash / shapes) % UInt32(all.count)))
    }
}
#endif
