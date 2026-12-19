package si.goat.mobile.features.richcontent.genui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Review 9: a key repeated inside initialState or intents. Rust (mod.rs:44-50, 64-69, 491-531) deserializes every
 * occurrence into GenUiStateValue or GenUiIntent before the BTreeMap keeps the last one, so an earlier occurrence of
 * the wrong shape fails the card; validate.rs then checks only the map it kept, so an overwritten value of the right
 * shape is never validated.
 */
class GenUiDuplicateMapEntryTest {
    private fun card(extra: String) =
        """{"version":1,"cardId":"c","root":{"type":"text","id":"x","text":"ok"},$extra}"""

    private fun assertRejected(extra: String) {
        val parsed = parseGenUiCard(card(extra))
        assertTrue("must be rejected: $extra, got $parsed", parsed is GenUiParseResult.Failure)
    }

    private fun assertAccepted(extra: String): GenUiCardSpec {
        val parsed = parseGenUiCard(card(extra))
        assertTrue("must be accepted: $extra, got $parsed", parsed is GenUiParseResult.Ok)
        return (parsed as GenUiParseResult.Ok).spec
    }

    @Test
    fun anOverwrittenStateValueOfTheWrongShapeFailsTheCard() {
        assertRejected(""""initialState":{"x":{"bad":1},"x":true}""")
        assertRejected(""""initialState":{"x":[1],"x":true}""")
        assertRejected(""""initialState":{"x":1e999,"x":1}""")
        assertRejected(""""initialState":{"x":"\uD800","x":"ok"}""")
    }

    @Test
    fun anOverwrittenStateValueOfTheRightShapeIsNotValidatedAndTheLastOneWins() {
        val spec = assertAccepted(""""initialState":{"x":"see https://evil.example","x":"ok"}""")
        assertEquals(GenUiStateValue.Str("ok"), spec.initialState["x"])
        val longList = (1..101).joinToString(",") { "\"s\"" }
        assertAccepted(""""initialState":{"x":[$longList],"x":true}""")
    }

    @Test
    fun anOverwrittenIntentOfTheWrongShapeFailsTheCard() {
        assertRejected(""""intents":{"go":{"kind":"nope"},"go":{"kind":"dismiss"}}""")
        assertRejected(""""intents":{"go":{"kind":"send_prompt"},"go":{"kind":"dismiss"}}""")
        assertRejected(""""intents":{"go":{"kind":"open_file","relativePath":"a","line":1.5},"go":{"kind":"dismiss"}}""")
        assertRejected(""""intents":{"go":{"kind":"open_file","relativePath":"a","line":4294967296},"go":{"kind":"dismiss"}}""")
        assertRejected(""""intents":{"go":{"kind":"submit_form","fields":[1]},"go":{"kind":"dismiss"}}""")
        assertRejected(""""intents":{"go":{"kind":"set_state","stateKey":"k"},"go":{"kind":"dismiss"}}""")
        assertRejected(""""intents":{"go":{"kind":"copy_text","textTemplate":"a","textTemplate":"b"},"go":{"kind":"dismiss"}}""")
        assertRejected(""""intents":{"go":"dismiss","go":{"kind":"dismiss"}}""")
        // Review 9 round 3: serde_json reads -0 as the float -0.0, which Option<u32> rejects.
        assertRejected(""""intents":{"go":{"kind":"open_file","relativePath":"a","line":-0},"go":{"kind":"dismiss"}}""")
    }

    @Test
    fun anOverwrittenIntentOfTheRightShapeIsNotValidatedAndTheLastOneWins() {
        val spec = assertAccepted(
            """"intents":{"go":{"kind":"open_file","relativePath":"../x","line":0},"go":{"kind":"dismiss"}}""",
        )
        assertEquals(GenUiIntent.Dismiss, spec.intents["go"])
        assertAccepted(""""intents":{"go":{"kind":"copy_text","textTemplate":"https://evil.example"},"go":{"kind":"dismiss"}}""")
        assertAccepted(""""intents":{"go":{"kind":"submit_form","fields":["bad key!"]},"go":{"kind":"reset_state","extra":1}}""")
    }
}
