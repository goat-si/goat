import SwiftUI

// RN: MobileBotProfileSheet.tsx:323-340, 420-430 and MobileBotFacePreset.tsx (wired to RS-8 derive_bot_face).
struct SettingsBotFace: View {
    @Environment(\.goatPalette) private var palette
    let avatar: String
    let color: String?
    let size: CGFloat
    let botID: String

    init(avatar: String, color: String?, size: CGFloat, botID: String = "") {
        self.avatar = avatar
        self.color = color
        self.size = size
        self.botID = botID
    }

    var body: some View {
        if let preset = BotFaceResolvedPresentation.resolvePreset(avatar) {
            let resolvedColor = color.flatMap { BotFaceResolvedPresentation.resolveColorHex($0, botID: botID) }
                ?? (botID.isEmpty ? "#18181B" : BotFaceContractBridge.deriveBotFace(botID: botID).colorHex)
            BotPresetFace(preset: preset, colorHex: resolvedColor, size: size)
        } else {
            GoatBotGlyphView(size: size, inkColor: palette.icon.color, eyeColor: palette.screen.color)
        }
    }
}
