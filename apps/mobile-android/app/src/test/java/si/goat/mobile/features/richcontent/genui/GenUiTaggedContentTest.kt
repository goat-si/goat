package si.goat.mobile.features.richcontent.genui

import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Review 9 round 2: GenUiNode, GenUiStateBinding and GenUiIntent are internally tagged enums (contract mod.rs:200-203,
 * 488-491), so serde buffers every key and value of the object into Content (serde private/de.rs TaggedContentVisitor)
 * before it picks the variant and ignores unknown fields. Buffering parses each value fully: an out-of-range number or
 * an unpaired surrogate anywhere inside a node, binding or intent fails the card, unknown fields and overwritten
 * duplicates included. Unknown fields of the card itself (a plain struct) are skipped without being parsed.
 */
class GenUiTaggedContentTest {
    private fun card(root: String = """{"type":"text","id":"x","text":"ok"}""", extra: String = "") =
        """{"version":1,"cardId":"c","root":$root$extra}"""

    private fun rejected(json: String) {
        val parsed = parseGenUiCard(json)
        assertTrue("must be rejected: $json, got $parsed", parsed is GenUiParseResult.Failure)
    }

    private fun accepted(json: String) {
        val parsed = parseGenUiCard(json)
        assertTrue("must be accepted: $json, got $parsed", parsed is GenUiParseResult.Ok)
    }

    @Test
    fun anythingInsideANodeIsParsedFully() {
        rejected(card(root = """{"type":"text","id":"x","text":"ok","extra":1e999}"""))
        rejected(card(root = """{"type":"text","id":"x","text":"ok","extra":"\uD800"}"""))
        rejected(card(root = """{"type":"text","id":"x","text":"ok","extra":{"deep":[1,{"n":-1e400}]}}"""))
        rejected(card(root = """{"type":"text","id":"x","text":"ok","\uDC00":1}"""))
        rejected(card(root = """{"type":"text","id":"x","text":"ok","extra":1e999,"extra":2}"""))
        rejected(
            card(root = """{"type":"stack","id":"s","children":[{"type":"text","id":"x","text":"ok","extra":1e999}]}"""),
        )
    }

    @Test
    fun anythingInsideABindingOrIntentIsParsedFully() {
        rejected(card(extra = ""","bindings":[{"kind":"text_template","nodeId":"x","template":"t","extra":1e999}]"""))
        rejected(card(extra = ""","intents":{"go":{"kind":"dismiss","extra":"\uD800"}}"""))
        rejected(card(extra = ""","intents":{"go":{"kind":"dismiss","extra":1e999},"go":{"kind":"dismiss"}}"""))
    }

    @Test
    fun unknownFieldsOfTheCardItselfAreSkippedUnparsed() {
        accepted(card(extra = ""","extra":1e999"""))
        accepted(card(extra = ""","extra":"\uD800""""))
        accepted(card(extra = ""","extra":{"nested":[1e999,"\uDC00"]}"""))
    }
}
