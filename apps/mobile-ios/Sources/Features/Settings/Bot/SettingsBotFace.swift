import SwiftUI

// RN: MobileBotProfileSheet.tsx:323-340, 420-430 and MobileBotFacePreset.tsx (wired to RS-8 derive_bot_face).
struct SettingsBotFace: View {
    let avatar: String
    let color: String?
    let size: CGFloat
    var botID = ""
    /// The large face of the edit sheet moves and answers touch.
    var isPreview = false

    var body: some View {
        BotDrawnFace(
            drawing: drawing, size: size, seed: avatar, request: isPreview ? .init(state: .idle, place: .sheet) : nil, isTouchable: isPreview
        )
    }

    private var drawing: BotDrawnFace.Drawing {
        guard let preset = BotFaceResolvedPresentation.resolvePreset(avatar) else { return .goat(colorHex: BotFacePaint.goatColor(color)) }
        let resolved = BotFaceResolvedPresentation.resolveExplicitColorHex(color)
            ?? (botID.isEmpty ? "#18181B" : BotFaceContractBridge.deriveBotFace(botID: botID).colorHex)
        return .preset(preset, colorHex: resolved)
    }
}
