package si.goat.mobile.features.bots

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

/** RN packages/client-runtime/src/goatBot/botColor.ts:42-59. */
fun botAvatarColor(bot: BotRosterEntry): Int? {
    if (bot.isMain) return null
    val value = bot.avatarColor ?: return null
    if (!Regex("^#[0-9A-Fa-f]{6}$").matches(value)) return null
    return (0xff000000L or value.substring(1).toLong(16)).toInt()
}
