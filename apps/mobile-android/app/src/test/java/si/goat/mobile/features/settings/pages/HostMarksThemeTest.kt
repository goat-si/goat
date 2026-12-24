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
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.marks.InlineMark

/** The `marks` tokens and the palette of the computer's theme (iOS HostMarksAndRowSlotsTests.swift, same cases). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class HostMarksThemeTest {
    private fun decode(theme: String, dark: Boolean = false) = GoatMarkTheme.decode(JSONObject(theme), dark, ::safeThemeColor)

    @Test fun tokensAreReadWithTheAppearancesOwnOverThem() {
        val theme = """{"marks":{"shape":"pill","intensity":"high","ranks":{"1":"#112233","9":"#fff"},"tones":{"good":"#00aa00","odd":"#fff"}},
            "variants":{"dark":{"canvas":"#000","marks":{"shape":"underline","tones":{"good":"#00ff00"}}}}}"""
        val light = decode(theme)
        assertEquals(GoatMarkTheme(GoatMarkTheme.Shape.PILL, GoatMarkTheme.Intensity.HIGH, mapOf(1 to Color(0xFF112233)), mapOf(InlineMark.Tone.GOOD to Color(0xFF00AA00))), light)
        val dark = decode(theme, dark = true)
        assertEquals(GoatMarkTheme.Shape.UNDERLINE, dark.shape)
        assertEquals(GoatMarkTheme.Intensity.HIGH, dark.intensity)
        assertEquals(Color(0xFF00FF00), dark.tones[InlineMark.Tone.GOOD])
    }

    @Test fun strangeValuesFallBackOneByOne() {
        val marks = decode("""{"marks":{"shape":7,"intensity":"loud","ranks":[1],"tones":{"warn":{"a":1},"good":"var(--x)","danger":"#c00"},"new":null}}""")
        assertEquals(GoatMarkTheme(tones = mapOf(InlineMark.Tone.DANGER to Color(0xFFCC0000))), marks)
        for (odd in listOf("null", "[]", "3", "\"x\"")) assertEquals(GoatMarkTheme.None, decode("""{"marks":$odd,"variants":$odd}"""))
        assertEquals(GoatMarkTheme.None, GoatMarkTheme.decode(null, false, ::safeThemeColor))
    }

    @Test fun intensityChoosesTheRanksThatAreDrawn() {
        for ((intensity, ranks) in GoatMarkTheme.Intensity.entries.zip(listOf(emptyList(), listOf(1), listOf(1, 2), listOf(1, 2, 3)))) {
            assertEquals(ranks, (1..3).filter { GoatMarkTheme(intensity = intensity).look(InlineMark(it), GoatTokens.LightColors) != null })
        }
        assertNull(GoatMarkTheme.None.look(InlineMark(1), GoatTokens.LightColors))
    }

    @Test fun wordsAndLinesCanBeReadInAnyThemeColor() {
        for (tokens in listOf(GoatTokens.LightColors, GoatTokens.DarkColors)) {
            for (color in listOf(0xFF000000, 0xFFFFFFFF, 0xFFFFFF00, 0xFF0000FF, 0xFF757575, 0xFF777777, 0xFF797979, 0xFF7B7B7B, 0xFF808080, 0x40FF0000).map(::Color)) {
                for (shape in GoatMarkTheme.Shape.entries - GoatMarkTheme.Shape.NONE) {
                    val marks = GoatMarkTheme(shape, GoatMarkTheme.Intensity.HIGH, tones = InlineMark.Tone.entries.associateWith { color })
                    for (rank in 1..3) {
                        val look = checkNotNull(marks.look(InlineMark(rank, InlineMark.Tone.DANGER), tokens))
                        val ink = look.ink
                        if (ink != null) {
                            assertEquals(1, rank)
                            assertTrue("$color", contrast(ink, look.color) >= 4.5f)
                        } else {
                            for (surface in listOf(tokens.screen, tokens.card, tokens.groupedCard)) assertTrue("$color", contrast(look.color, surface) >= 3f)
                        }
                    }
                }
            }
        }
    }

    @Test fun ranksAndTonesTakeTheContractsColors() {
        val marks = GoatMarkTheme(
            GoatMarkTheme.Shape.PLATE, GoatMarkTheme.Intensity.HIGH,
            ranks = mapOf(1 to Color(0xFF101010), 2 to Color(0xFF202020)), tones = mapOf(InlineMark.Tone.NEUTRAL to Color(0xFF303030)),
        )
        fun look(rank: Int, tone: InlineMark.Tone = InlineMark.Tone.NEUTRAL) = marks.look(InlineMark(rank, tone), GoatTokens.LightColors)
        assertEquals(GoatMarkTheme.Look(GoatMarkTheme.Shape.PLATE, Color(0xFF101010), Color.White, 0, true), look(1))
        assertEquals(GoatMarkTheme.Look(GoatMarkTheme.Shape.UNDERLINE, Color(0xFF202020), null, 2, true), look(2))
        assertEquals(GoatMarkTheme.Look(GoatMarkTheme.Shape.UNDERLINE, Color(0xFF303030), null, 1, false), look(3))
        assertEquals(Color(0xFF15803D), look(1, InlineMark.Tone.GOOD)?.color)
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
