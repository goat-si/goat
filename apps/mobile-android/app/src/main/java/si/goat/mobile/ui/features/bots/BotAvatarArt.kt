package si.goat.mobile.ui.features.bots

import androidx.compose.ui.graphics.Color

/** RN features/workspace/WorkspaceBotGlyph.tsx:16-70 and packages/goat2-client/src/shared/botFaceHead.ts:46-53. */
internal fun botAvatarArt(shape: String, ink: Color, screen: Color): BotAvatarArt {
    if (shape == "goat") {
        val head = "M5.5 13 a6.5 7.1 0 1 1 13 0 a6.5 7.1 0 1 1 -13 0 Z M6.2 10.4 C5.7 11.2 4.9 12.1 4 12.4 C3.5 12.55 2.95 12.4 2.75 11.9 C2.55 11.4 2.75 10.6 3.1 10 C3.7 9 4.9 8.1 6 7.6 C6.8 7.25 7.6 7.05 8.6 7.1 Z M15.4 7.1 C16.4 7.05 17.2 7.25 18 7.6 C19.1 8.1 20.3 9 20.9 10 C21.25 10.6 21.45 11.4 21.25 11.9 C21.05 12.4 20.5 12.55 20 12.4 C19.1 12.1 18.3 11.2 17.8 10.4 Z M8.3 7.8 C8.1 6.2 8.3 4.7 9 3.6 C9.8 4.5 10.5 5.6 10.9 6.9 Z M13.1 6.9 C13.5 5.6 14.2 4.5 15 3.6 C15.7 4.7 15.9 6.2 15.7 7.8 Z"
        val goatEyes = "M8.104 11.361 A0.9 0.9 0 0 1 9.894 11.549 L9.696 13.439 A0.9 0.9 0 0 1 7.906 13.251 Z M14.106 11.549 A0.9 0.9 0 0 1 15.896 11.361 L16.094 13.251 A0.9 0.9 0 0 1 14.304 13.439 Z"
        return BotAvatarArt(2f, 2f, 20f, 20f, .86f, listOf(BotArtPath(head, ink), BotArtPath(goatEyes, screen)))
    }
    val preset = requireNotNull(botFaceShapes[shape]) { "Unsupported bot avatar shape: $shape" }
    fun eye(x: Float, y: Float): String {
        val cx = x + 1.6f
        val cy = y + 3.3f
        return "M ${cx - 1.6f} ${cy - 1.7f} a 1.6 1.6 0 0 1 3.2 0 v 3.4 a 1.6 1.6 0 0 1 -3.2 0 z"
    }
    val presetEyes = eye(preset.leftX, preset.leftY) + " " + eye(preset.rightX, preset.rightY)
    return BotAvatarArt(0f, 0f, 40f, 40f, 1f, listOf(BotArtPath(preset.path, ink), BotArtPath(presetEyes, screen)))
}
