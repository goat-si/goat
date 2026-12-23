import Foundation

/// A row of the bot color pickers.
struct SettingsBotColorOption {
    let name: String
    let value: String
    static let all = BotPalette.all.map { SettingsBotColorOption(name: $0.label, value: $0.hex) }

    /// The preset a saved colour stands for. The web app saves names ("zinc"), the phone hex codes, in either case.
    static func preset(for saved: String?) -> SettingsBotColorOption? {
        let color = BotPalette.resolve(saved)
        return color.source == .palette ? all.first { $0.value == color.hex } : nil
    }

    /// The picker row of a saved colour: its preset, or the colour itself for a custom one.
    static func selection(_ saved: String) -> String { preset(for: saved)?.value ?? saved }

    /// Whether two saved colours are the same choice, so that "zinc" and its hex code are no change.
    static func isSame(_ first: String?, _ second: String?) -> Bool {
        first.map(selection)?.lowercased() == second.map(selection)?.lowercased()
    }

    /// What to save for a picked row. The saved colour picked again keeps its saved text, so it is not sent as a change.
    static func picked(_ value: String, saved: String) -> String { isSame(value, saved) ? saved : value }
}
