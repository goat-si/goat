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
}
