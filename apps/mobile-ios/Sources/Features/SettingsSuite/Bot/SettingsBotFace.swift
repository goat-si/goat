import SwiftUI

// RN: MobileBotProfileSheet.tsx:323-340, 420-430 and MobileBotFacePreset.tsx.
struct SettingsBotFace: View {
    @Environment(\.goatPalette) private var palette
    let avatar: String
    let color: String?
    let size: CGFloat

    var body: some View {
        if let preset = BotFacePresets.shapes.first(where: { $0.id == avatar }) {
            BotPresetFace(preset: preset, colorHex: color ?? BotFacePresets.colors[0].hex, size: size)
        } else {
            GoatBotGlyphView(size: size, inkColor: palette.icon.color, eyeColor: palette.screen.color)
        }
    }
}
