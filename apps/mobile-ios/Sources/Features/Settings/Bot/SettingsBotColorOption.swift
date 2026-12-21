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
}
