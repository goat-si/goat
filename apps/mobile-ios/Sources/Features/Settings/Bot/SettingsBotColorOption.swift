import Foundation

// RN: MobileBotColorField.tsx:8-26; packages/bot-face/src/shapes.ts:213-257.
struct SettingsBotColorOption {
    let name: String
    let value: String
    static let all: [SettingsBotColorOption] = [
        .init(name: "Zinc", value: "#18181B"), .init(name: "Slate", value: "#5F6672"),
        .init(name: "Stone", value: "#8C8279"), .init(name: "Clay", value: "#B4644A"),
        .init(name: "Ember", value: "#E9782F"), .init(name: "Wheat", value: "#D6A23F"),
        .init(name: "Moss", value: "#5C9A57"), .init(name: "Glacier", value: "#3E9DA0"),
        .init(name: "Goat", value: "#1B4ED8"), .init(name: "Dusk", value: "#7259D6"),
        .init(name: "Heather", value: "#BE5A97"),
    ]

    /// The preset a saved colour stands for. The web app saves names ("zinc"), the phone hex codes, in either case.
    static func preset(for saved: String?) -> SettingsBotColorOption? {
        guard let hex = BotFaceResolvedPresentation.resolveExplicitColorHex(saved) else { return nil }
        let value = (hex.hasPrefix("#") ? hex : "#" + hex).uppercased()
        return all.first { $0.value == value }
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
