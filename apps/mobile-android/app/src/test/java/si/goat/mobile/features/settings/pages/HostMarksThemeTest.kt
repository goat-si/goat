package si.goat.mobile.features.settings.pages

import androidx.compose.ui.graphics.Color
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.features.richcontent.marks.InlineMark

/** The `marks` tokens and the palette of the computer's theme (iOS HostMarksAndRowSlotsTests.swift, same cases). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class HostMarksThemeTest {
    private fun decode(theme: String, dark: Boolean = false) = GoatMarkTheme.decode(JSONObject(theme), dark, ::safeThemeColor)

    @Test fun strangeValuesFallBackOneByOne() {
        val marks = decode("""{"marks":{"shape":7,"intensity":"loud","ranks":[1],"tones":{"warn":{"a":1},"good":"var(--x)","danger":"#c00"},"new":null}}""")
        assertEquals(GoatMarkTheme(tones = mapOf(InlineMark.Tone.DANGER to Color(0xFFCC0000))), marks)
        for (odd in listOf("null", "[]", "3", "\"x\"")) assertEquals(GoatMarkTheme.None, decode("""{"marks":$odd,"variants":$odd}"""))
        assertEquals(GoatMarkTheme.None, GoatMarkTheme.decode(null, false, ::safeThemeColor))
    }

    @Test fun surfacesNoTextCanBeReadOnFallBackToStock() {
        val appearance = JSONObject("""{"themeId":"t","environmentTheme":{"id":"t","appearance":"light","colors":{"canvas":"#ffffff","surface":"#ffffff","surfaceRaised":"#000000","text":"#ffffff"}}}""")
        val tokens = checkNotNull(computerThemeTokens(appearance, darkTheme = false, phoneHasOwnTheme = false))
        for (surface in listOf(tokens.screen, tokens.card, tokens.groupedCard)) {
            for (ink in listOf(tokens.foreground, tokens.foregroundMuted, tokens.link)) assertTrue(contrast(ink, surface) >= 4.5f)
        }
        assertNotNull(selectedCustomTheme(appearance))
        assertNull(selectedCustomTheme(JSONObject("""{"themeId":"other","environmentTheme":{"id":"t"}}""")))
        assertNull(selectedCustomTheme(JSONObject("""{"themeId":null,"environmentTheme":{"id":"null"}}""")))
    }
}
