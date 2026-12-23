package si.goat.mobile.core

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.goatContrast
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.botAvatarColor
import si.goat.mobile.features.bots.chat.goatBotFaceEntry
import si.goat.mobile.features.bots.readableBotAccent

/** Web and the computer save the name of a color (packages/bot-face/src/shapes.ts COLORS); the phone saves its hex. Both are the same color. */
class BotNamedColorTest {
    private val palette = mapOf(
        "zinc" to 0xff18181B, "slate" to 0xff5F6672, "stone" to 0xff8C8279, "clay" to 0xffB4644A, "ember" to 0xffE9782F, "wheat" to 0xffD6A23F,
        "moss" to 0xff5C9A57, "glacier" to 0xff3E9DA0, "goat" to 0xff1B4ED8, "dusk" to 0xff7259D6, "heather" to 0xffBE5A97,
    )

    private fun colorOf(saved: String?, main: Boolean = false) = botAvatarColor(BotRosterEntry("a", "Helper", isMain = main, avatarColor = saved))

    @Test
    fun everyNameOfTheWebPaletteIsItsColor() {
        for ((name, argb) in palette) {
            assertEquals(name, argb.toInt(), colorOf(name))
            assertEquals("Case and spaces do not matter", argb.toInt(), colorOf(" ${name.uppercase()} "))
            assertEquals("The main bot stays neutral", null, colorOf(name, main = true))
        }
        assertEquals(0xff336699.toInt(), colorOf("#369"))
        for (unknown in listOf(null, "", "red", "zinc2", "#12", "#12345g")) assertEquals("$unknown", null, colorOf(unknown))
    }

    @Test
    fun theChatShowsTheNamedColorInsteadOfOneMadeFromTheId() {
        for ((name, argb) in palette) {
            val entry = goatBotFaceEntry(botId = "bot-1", botName = "Alpha", isMember = true, avatar = "cat", avatarColor = name)
            assertEquals(name, argb.toInt(), botAvatarColor(entry))
        }
    }

    @Test
    fun everyColorCanBeSeenInTheDarkAndIsUntouchedInTheLight() {
        for (theme in GoatThemePaletteId.entries) for ((name, argb) in palette) {
            val color = Color(argb)
            val dark = GoatThemePalettes.tokensFor(theme, true)
            val shown = readableBotAccent(color, dark)
            fun reads(it: Color) = goatContrast(it, dark.screen) >= 3f && goatContrast(it, dark.card) >= 3f
            assertTrue("$name on dark $theme is $shown", reads(shown))
            if (reads(color)) assertEquals("$name already reads on dark $theme", color, shown)
            assertEquals("$name on light $theme", color, readableBotAccent(color, GoatThemePalettes.tokensFor(theme, false)))
        }
    }
}
