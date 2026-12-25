package si.goat.mobile.features.bots

import androidx.compose.ui.graphics.Color
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.reaching

sealed interface BotAvatarChoice {
    data class Shape(val value: String) : BotAvatarChoice
    data class Picture(val value: String) : BotAvatarChoice
}

/** RN features/goat-bot/goatBotAvatarPicture.ts:9-21 and mobileGoatBotMembers.ts:9-14. */
fun botAvatarChoice(bot: BotRosterEntry): BotAvatarChoice {
    val value = bot.avatar.trim()
    if (value == "goat" || value == "circle" || value == "square") return BotAvatarChoice.Shape("goat")
    if (value in setOf("round", "squircle", "bean", "pebble", "hex", "tri", "cloud", "flower", "drop", "diamond", "shield", "tall", "cat", "star", "clover", "ghost")) return BotAvatarChoice.Shape(value)
    if (value.isNotEmpty()) return BotAvatarChoice.Picture(value)
    if (bot.isMain || bot.name.isBlank()) return BotAvatarChoice.Shape("goat")
    val name = bot.name.trim()
    return BotAvatarChoice.Picture(name.substring(0, Character.charCount(name.codePointAt(0))).uppercase())
}

/** The color a computer stores for a bot nobody picked one for (botMethods.ts DEFAULT_FACE_COLOR). */
internal const val BOT_NEUTRAL_COLOR = "#64748B"

/** The color saved for a member bot, by name (Web and the computer) or as hex (this phone). */
fun botAvatarColor(bot: BotRosterEntry): Int? {
    if (bot.isMain) return null
    val hex = BotFaceContractBridge.isExplicitHexColor(bot.avatarColor) ?: return null
    return (0xff000000L or hex.substring(1).toLong(16)).toInt()
}

/** WCAG 2.2 1.4.11 for the shape of a face against what it lies on. */
private const val FACE_CONTRAST = 3f

/** The chosen color, on a dark theme only as much lighter as it takes to see the face. Zinc is nearly the color of the dark screen. */
internal fun readableBotAccent(accent: Color, colors: GoatColorTokens): Color =
    if (colors.isDark) accent.reaching(FACE_CONTRAST, listOf(colors.screen, colors.card), Color.White) else accent
