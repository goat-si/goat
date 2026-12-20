package si.goat.mobile.features.richcontent.genui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Work and memory bounds of the GenUI runtime (review 6 round 2). RN runtime.ts:129-133 and 210-214 join
 * computed sources without a cap, so a valid card that chains join bindings on one key multiplies the value's
 * length by up to 16 per binding. Kotlin caps a computed string at MAX_COMPUTED_STRING_CHARS before allocating.
 */
class GenUiRuntimeBoundsTest {
    private fun card(initial: String, bindings: List<String>): GenUiCardSpec {
        val json = """{"version":1,"cardId":"c","initialState":{"x":"$initial"},"bindings":[${bindings.joinToString(",")}],"root":{"type":"divider","id":"r"}}"""
        val parsed = parseGenUiCard(json)
        assertTrue("card must validate: $parsed", parsed is GenUiParseResult.Ok)
        return (parsed as GenUiParseResult.Ok).spec
    }

    private fun joinX(target: String) =
        """{"kind":"computed","targetKey":"$target","op":"join","sourceKeys":["x","x","x","x","x","x","x","x"],"separator":""}"""

    @Test
    fun aComputedJoinIsCappedAtTheStateStringBound() {
        val spec = card("a".repeat(600), listOf(joinX("y")))
        val y = (evaluateGenUiBindings(spec, createGenUiCardState(spec)).values["y"] as GenUiStateValue.Str).value
        assertEquals(4_096, y.length)
        assertTrue(y.all { it == 'a' })
    }

    // The reviewer's input: 12 chained 8-way joins on one key would need 8^12 chars uncapped.
    @Test
    fun chainedJoinsOnOneKeyStayBounded() {
        val spec = card("a", List(12) { joinX("x") })
        val x = (evaluateGenUiBindings(spec, createGenUiCardState(spec)).values["x"] as GenUiStateValue.Str).value
        assertEquals(MAX_COMPUTED_STRING_CHARS, x.length)
    }

    @Test
    fun aShortJoinIsUnchanged() {
        val spec = card(
            "b",
            listOf("""{"kind":"computed","targetKey":"y","op":"join","sourceKeys":["x","missing","x"]}"""),
        )
        assertEquals(GenUiStateValue.Str("b, b"), evaluateGenUiBindings(spec, createGenUiCardState(spec)).values["y"])
    }

    /** RN runtime.ts:64-74 written the direct way, as the reference for the incremental Kotlin build. */
    private fun rnInterpolate(template: String, values: Map<String, GenUiStateValue>): String {
        val rendered = Regex("""\{\{\s*([A-Za-z0-9_.-]{1,64})\s*\}\}""").replace(template) { m ->
            when (val v = values[m.groupValues[1]]) {
                is GenUiStateValue.Str -> v.value
                is GenUiStateValue.Number -> v.value.toLong().toString()
                else -> ""
            }
        }
        val sanitized = rendered.replace(Regex("[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]"), "")
        return if (sanitized.length > MAX_INTERPOLATED_CHARS) sanitized.substring(0, MAX_INTERPOLATED_CHARS) else sanitized
    }

    @Test
    fun interpolationMatchesRnAndNeverPassesTheCap() {
        val long = "z".repeat(4_000) + "\u0001" + "q".repeat(96)
        val values = mapOf("v" to GenUiStateValue.Str(long), "n" to GenUiStateValue.Number(7.0))
        val templates = listOf(
            "Hello {{ v }}!",
            "{{n}} items, {{missing}} gone \u0007bell",
            "{{v}}".repeat(800),
            "a{{v}}b{{v}}c{{v}}d",
            "x".repeat(8_191) + "{{n}}{{n}}",
        )
        for (template in templates) {
            val got = interpolateGenUiTemplate(template, values)
            assertEquals(rnInterpolate(template, values), got)
            assertTrue(got.length <= MAX_INTERPOLATED_CHARS)
        }
    }

    // Review 7: an oversized card is refused by length before any UTF-8 encoding of the whole input.
    @Test
    fun oversizedCardsAreRefusedAsPayloadTooLarge() {
        for (raw in listOf("a".repeat(5_000_000), "é".repeat(MAX_CARD_BYTES / 2 + 1), "{" + " ".repeat(MAX_CARD_BYTES) + "}")) {
            val parsed = parseGenUiCard(raw)
            assertEquals("payload_too_large", (parsed as GenUiParseResult.Failure).code)
        }
    }
}
