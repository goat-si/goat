package si.goat.mobile.features.richcontent.genui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Every field and limit of a card at its edge, through the Rust library and the decoder:
 * - every zero-egress / script / CSS / protocol-relative URL marker across every string-bearing field class
 * - every collection, numeric, identifier, and string cap at exact bound and one past
 * - every bad enum value, unknown node/intent/binding type, unknown intent ref, and version != 1.
 */
class GenUiBoundsAndEgressTest {

    @Test
    fun blocksEveryEgressAndScriptMarkerAcrossAllStringFieldClasses() {
        val markers = listOf(
            "http://example.com",
            "HTTPS://EXAMPLE.COM/x",
            "javascript:alert(1)",
            "VBScript:msgbox(1)",
            "data:text/html,hi",
            "blob:https-fake",
            "file:/etc/passwd",
            "about:blank",
            "background: URL(x)",
            "@IMPORT 'a.css'",
            "<SCRIPT>x</script>",
            "<iframe src=x>",
            "<object data=x>",
            "<embed src=x>",
            "Load //evil.example/pixel.png",
            "See //evil.example for details",
            "Go //localhost:8080/a",
            "Go //[::1]/a",
            "//localhost\u0130",
            "//localhost\u212A",
        )

        // Check every marker in card title
        for (marker in markers) {
            val res = parseGenUiCard("""{"version":1,"cardId":"eg","title":${q(marker)},"root":{"type":"divider","id":"d"}}""")
            assertEquals("marker <$marker> in title", "egress_or_script_blocked", (res as GenUiParseResult.Failure).code)
        }

        // N16-201: for every one of the 14 markers, uppercasing an ASCII letter or placing a
        // non-ASCII case-folding neighbour (U+0130, U+212A) after it still rejects.
        val tokens = listOf(
            "http://", "https://", "javascript:", "vbscript:", "data:", "blob:", "file:", "about:", "url(", "@import",
            "<script", "<iframe", "<object", "<embed",
        )
        for (marker in tokens) {
            val letterIdx = marker.indexOfFirst { it in 'a'..'z' }
            assertTrue("marker <$marker> should contain an ASCII letter", letterIdx >= 0)
            val upperOne = marker.substring(0, letterIdx) +
                marker[letterIdx].uppercaseChar() +
                marker.substring(letterIdx + 1)
            for (variant in listOf(upperOne, marker + "\u0130", marker + "\u212A")) {
                val res = parseGenUiCard("""{"version":1,"cardId":"eg","title":${q(variant)},"root":{"type":"divider","id":"d"}}""")
                assertTrue("Expected failure for <$variant>, got $res", res is GenUiParseResult.Failure)
                assertEquals("variant <$variant>", "egress_or_script_blocked", (res as GenUiParseResult.Failure).code)
            }
        }

        // Contract at goat2 6c9e189b4f (#6768): every Unicode White_Space scalar and U+FEFF is a boundary before //
        // (GenUiContractTextVectorsTest checks all 25); U+001C..U+001F are not White_Space and stay accepted.
        val blockedUnicodeBoundaries = listOf(
            "\\u00A0//evil.example/a",
            "\\uFEFF//evil.example/a",
            "\\u1680//evil.example/a",
            "\\u2003//evil.example/a",
            "\\u2028//evil.example/a",
            "\\u202F//evil.example/a",
            "\\u3000//evil.example/a",
        )
        for (escapedTitle in blockedUnicodeBoundaries) {
            val res = parseGenUiCard("""{"version":1,"cardId":"eg","title":"$escapedTitle","root":{"type":"divider","id":"d"}}""")
            assertEquals(escapedTitle, "egress_or_script_blocked", (res as GenUiParseResult.Failure).code)
        }
        val acceptedNonAsciiAndControlBoundaries = listOf(
            "\\u001C//evil.example/a",
            "\\u001D//evil.example/a",
            "\\u001E//evil.example/a",
            "\\u001F//evil.example/a",
        )
        for (escapedTitle in acceptedNonAsciiAndControlBoundaries) {
            assertOk("""{"version":1,"cardId":"eg","title":"$escapedTitle","root":{"type":"divider","id":"d"}}""")
        }

        // Check representative marker across every string-bearing field class
        val bad = "see https://evil.example/x"
        val fieldClassPayloads = listOf(
            "title" to """{"version":1,"cardId":"c","title":${q(bad)},"root":{"type":"divider","id":"d"}}""",
            "subtitle" to """{"version":1,"cardId":"c","subtitle":${q(bad)},"root":{"type":"divider","id":"d"}}""",
            "initialState.string" to """{"version":1,"cardId":"c","initialState":{"s":${q(bad)}},"root":{"type":"divider","id":"d"}}""",
            "initialState.list" to """{"version":1,"cardId":"c","initialState":{"s":[${q(bad)}]},"root":{"type":"divider","id":"d"}}""",
            "section.title" to """{"version":1,"cardId":"c","root":{"type":"section","id":"s","title":${q(bad)},"children":[]}}""",
            "divider.label" to """{"version":1,"cardId":"c","root":{"type":"divider","id":"d","label":${q(bad)}}}""",
            "tabs.label" to """{"version":1,"cardId":"c","root":{"type":"tabs","id":"t","tabs":[{"id":"t1","label":${q(bad)},"children":[]}]}}""",
            "heading.text" to """{"version":1,"cardId":"c","root":{"type":"heading","id":"h","text":${q(bad)}}}""",
            "text.text" to """{"version":1,"cardId":"c","root":{"type":"text","id":"t","text":${q(bad)}}}""",
            "badge.label" to """{"version":1,"cardId":"c","root":{"type":"badge","id":"b","label":${q(bad)}}}""",
            "metric.delta" to """{"version":1,"cardId":"c","root":{"type":"metric","id":"m","label":"L","value":"1","delta":${q(bad)}}}""",
            "key_value.value" to """{"version":1,"cardId":"c","root":{"type":"key_value","id":"kv","items":[{"key":"k","value":${q(bad)}}]}}""",
            "table.cell" to """{"version":1,"cardId":"c","root":{"type":"table","id":"t","columns":[{"key":"a","label":"A"}],"rows":[[${q(bad)}]]}}""",
            "code.code" to """{"version":1,"cardId":"c","root":{"type":"code","id":"c1","code":${q(bad)}}}""",
            "progress.label" to """{"version":1,"cardId":"c","root":{"type":"progress","id":"p","value":1,"label":${q(bad)}}}""",
            "callout.body" to """{"version":1,"cardId":"c","root":{"type":"callout","id":"c1","body":${q(bad)}}}""",
            "list.item" to """{"version":1,"cardId":"c","root":{"type":"list","id":"l","items":[{"text":${q(bad)}}]}}""",
            "button.label" to """{"version":1,"cardId":"c","intents":{"go":{"kind":"dismiss"}},"root":{"type":"button","id":"b","label":${q(bad)},"intentId":"go"}}""",
            "text_input.placeholder" to """{"version":1,"cardId":"c","root":{"type":"text_input","id":"i","label":"L","stateKey":"k","placeholder":${q(bad)}}}""",
            "select.option.desc" to """{"version":1,"cardId":"c","root":{"type":"select","id":"s","label":"L","stateKey":"k","options":[{"value":"v","label":"L","description":${q(bad)}}]}}""",
            "toggle.description" to """{"version":1,"cardId":"c","root":{"type":"toggle","id":"t","label":"L","stateKey":"k","description":${q(bad)}}}""",
            "slider.unit" to """{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"L","stateKey":"k","min":0,"max":1,"unit":${q(bad)}}}""",
            "radio.option.label" to """{"version":1,"cardId":"c","root":{"type":"radio_group","id":"r","label":"L","stateKey":"k","options":[{"value":"v","label":${q(bad)}}]}}""",
            "binding.text_template" to """{"version":1,"cardId":"c","bindings":[{"kind":"text_template","nodeId":"d","template":${q(bad)}}],"root":{"type":"divider","id":"d"}}""",
            "binding.computed.sep" to """{"version":1,"cardId":"c","bindings":[{"kind":"computed","targetKey":"x","op":"join","sourceKeys":["a"],"separator":${q(bad)}}],"root":{"type":"divider","id":"d"}}""",
            "intent.send_prompt" to """{"version":1,"cardId":"c","intents":{"a":{"kind":"send_prompt","promptTemplate":${q(bad)}}},"root":{"type":"divider","id":"d"}}""",
            "intent.submit_form.title" to """{"version":1,"cardId":"c","intents":{"a":{"kind":"submit_form","title":${q(bad)},"fields":["x"]}},"root":{"type":"divider","id":"d"}}""",
            "intent.set_state.value" to """{"version":1,"cardId":"c","intents":{"a":{"kind":"set_state","stateKey":"x","value":${q(bad)}}},"root":{"type":"divider","id":"d"}}""",
            "intent.copy_text" to """{"version":1,"cardId":"c","intents":{"a":{"kind":"copy_text","textTemplate":${q(bad)}}},"root":{"type":"divider","id":"d"}}""",
            "intent.run_command.rationale" to """{"version":1,"cardId":"c","intents":{"a":{"kind":"run_command_proposal","commandTemplate":"ls","rationale":${q(bad)}}},"root":{"type":"divider","id":"d"}}""",
        )
        for ((label, payload) in fieldClassPayloads) {
            val res = parseGenUiCard(payload)
            assertEquals("egress in $label", "egress_or_script_blocked", (res as GenUiParseResult.Failure).code)
        }
    }

    @Test
    fun enforcesEveryCollectionStringIdentifierAndNumericBoundAtExactEdgeAndOnePast() {
        // initialState 128 vs 129
        fun stateEntries(n: Int) = (1..n).joinToString(",") { "\"k$it\":1" }
        assertOk("""{"version":1,"cardId":"c","initialState":{${stateEntries(128)}},"root":{"type":"divider","id":"d"}}""")
        assertCode("too_many_state_entries", """{"version":1,"cardId":"c","initialState":{${stateEntries(129)}},"root":{"type":"divider","id":"d"}}""")

        // intents 64 vs 65
        fun intentEntries(n: Int) = (1..n).joinToString(",") { "\"i$it\":{\"kind\":\"dismiss\"}" }
        assertOk("""{"version":1,"cardId":"c","intents":{${intentEntries(64)}},"root":{"type":"divider","id":"d"}}""")
        assertCode("too_many_intents", """{"version":1,"cardId":"c","intents":{${intentEntries(65)}},"root":{"type":"divider","id":"d"}}""")

        // bindings 128 vs 129
        fun bindingEntries(n: Int) = (1..n).joinToString(",") { """{"kind":"text_template","nodeId":"d","template":"x"}""" }
        assertOk("""{"version":1,"cardId":"c","bindings":[${bindingEntries(128)}],"root":{"type":"divider","id":"d"}}""")
        assertCode("too_many_bindings", """{"version":1,"cardId":"c","bindings":[${bindingEntries(129)}],"root":{"type":"divider","id":"d"}}""")

        // submit_form.fields 128 vs 129 (contract validate.rs:615 uses collection_too_large)
        fun fieldNames(n: Int) = (1..n).joinToString(",") { "\"f$it\"" }
        assertOk("""{"version":1,"cardId":"c","intents":{"s":{"kind":"submit_form","fields":[${fieldNames(128)}]}},"root":{"type":"divider","id":"d"}}""")
        assertCode("collection_too_large", """{"version":1,"cardId":"c","intents":{"s":{"kind":"submit_form","fields":[${fieldNames(129)}]}},"root":{"type":"divider","id":"d"}}""")

        // StringList 100 vs 101
        fun strItems(n: Int) = (1..n).joinToString(",") { "\"s\"" }
        assertOk("""{"version":1,"cardId":"c","initialState":{"arr":[${strItems(100)}]},"root":{"type":"divider","id":"d"}}""")
        assertCode("collection_too_large", """{"version":1,"cardId":"c","initialState":{"arr":[${strItems(101)}]},"root":{"type":"divider","id":"d"}}""")

        // key_value.items 100 vs 101
        fun kvItems(n: Int) = (1..n).joinToString(",") { """{"key":"k","value":"v"}""" }
        assertOk("""{"version":1,"cardId":"c","root":{"type":"key_value","id":"kv","items":[${kvItems(100)}]}}""")
        assertCode("collection_too_large", """{"version":1,"cardId":"c","root":{"type":"key_value","id":"kv","items":[${kvItems(101)}]}}""")

        // list.items 100 vs 101
        fun listItems(n: Int) = (1..n).joinToString(",") { """{"text":"x"}""" }
        assertOk("""{"version":1,"cardId":"c","root":{"type":"list","id":"l","items":[${listItems(100)}]}}""")
        assertCode("collection_too_large", """{"version":1,"cardId":"c","root":{"type":"list","id":"l","items":[${listItems(101)}]}}""")

        // table columns 0, 1, 12, 13; rows 100 vs 101; row wider than columns
        fun tableCols(n: Int) = (1..n).joinToString(",") { """{"key":"c$it","label":"C$it"}""" }
        fun tableRows(n: Int) = (1..n).joinToString(",") { """["v"]""" }
        assertCode("invalid_table_columns", """{"version":1,"cardId":"c","root":{"type":"table","id":"t","columns":[],"rows":[]}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"table","id":"t","columns":[${tableCols(1)}],"rows":[${tableRows(100)}]}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"table","id":"t","columns":[${tableCols(12)}],"rows":[]}}""")
        assertCode("invalid_table_columns", """{"version":1,"cardId":"c","root":{"type":"table","id":"t","columns":[${tableCols(13)}],"rows":[]}}""")
        assertCode("collection_too_large", """{"version":1,"cardId":"c","root":{"type":"table","id":"t","columns":[${tableCols(1)}],"rows":[${tableRows(101)}]}}""")
        assertCode("invalid_table_row", """{"version":1,"cardId":"c","root":{"type":"table","id":"t","columns":[${tableCols(1)}],"rows":[["a","b"]]}}""")

        // tabs 0, 1, 12, 13
        fun tabItems(n: Int) = (1..n).joinToString(",") { """{"id":"t$it","label":"T$it","children":[]}""" }
        assertCode("invalid_tabs", """{"version":1,"cardId":"c","root":{"type":"tabs","id":"t","tabs":[]}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"tabs","id":"t","tabs":[${tabItems(1)}]}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"tabs","id":"t","tabs":[${tabItems(12)}]}}""")
        assertCode("invalid_tabs", """{"version":1,"cardId":"c","root":{"type":"tabs","id":"t","tabs":[${tabItems(13)}]}}""")

        // select & radio_group options 0, 1, 100, 101
        fun opts(n: Int) = (1..n).joinToString(",") { """{"value":"v$it","label":"L$it"}""" }
        for (nodeType in listOf("select", "radio_group")) {
            assertCode("invalid_options", """{"version":1,"cardId":"c","root":{"type":"$nodeType","id":"n","label":"L","stateKey":"k","options":[]}}""")
            assertOk("""{"version":1,"cardId":"c","root":{"type":"$nodeType","id":"n","label":"L","stateKey":"k","options":[${opts(1)}]}}""")
            assertOk("""{"version":1,"cardId":"c","root":{"type":"$nodeType","id":"n","label":"L","stateKey":"k","options":[${opts(100)}]}}""")
            assertCode("invalid_options", """{"version":1,"cardId":"c","root":{"type":"$nodeType","id":"n","label":"L","stateKey":"k","options":[${opts(101)}]}}""")
        }

        // computed.sourceKeys 0, 1, 16, 17
        assertCode("invalid_computed_sources", """{"version":1,"cardId":"c","bindings":[{"kind":"computed","targetKey":"t","op":"count","sourceKeys":[]}],"root":{"type":"divider","id":"d"}}""")
        assertOk("""{"version":1,"cardId":"c","bindings":[{"kind":"computed","targetKey":"t","op":"count","sourceKeys":[${fieldNames(16)}]}],"root":{"type":"divider","id":"d"}}""")
        assertCode("invalid_computed_sources", """{"version":1,"cardId":"c","bindings":[{"kind":"computed","targetKey":"t","op":"count","sourceKeys":[${fieldNames(17)}]}],"root":{"type":"divider","id":"d"}}""")

        // string length 4,096 vs 4,097 Unicode scalar values (contract validate.rs:113 chars().count())
        assertOk("""{"version":1,"cardId":"c","title":"${"a".repeat(4_096)}","root":{"type":"divider","id":"d"}}""")
        assertCode("string_too_long", """{"version":1,"cardId":"c","title":"${"a".repeat(4_097)}","root":{"type":"divider","id":"d"}}""")
        // Astral characters: 4,096 code points = 8,192 UTF-16 units (accepted under contract, 4,097 rejected)
        val astral4096 = "\uD83D\uDE00".repeat(4_096)
        assertEquals(8_192, astral4096.length)
        assertOk("""{"version":1,"cardId":"c","title":"$astral4096","root":{"type":"divider","id":"d"}}""")
        assertCode("string_too_long", """{"version":1,"cardId":"c","title":"${astral4096}\uD83D\uDE00","root":{"type":"divider","id":"d"}}""")

        // identifier length 0, 1, 64, 65 and disallowed chars
        assertCode("invalid_identifier", """{"version":1,"cardId":"","root":{"type":"divider","id":"d"}}""")
        assertOk("""{"version":1,"cardId":"${"a".repeat(64)}","root":{"type":"divider","id":"A_b-1.2"}}""")
        assertCode("invalid_identifier", """{"version":1,"cardId":"${"a".repeat(65)}","root":{"type":"divider","id":"d"}}""")
        assertCode("invalid_identifier", """{"version":1,"cardId":"bad id","root":{"type":"divider","id":"d"}}""")
        assertCode("invalid_identifier", """{"version":1,"cardId":"bad/id","root":{"type":"divider","id":"d"}}""")

        // grid.columns 0, 1, 4, 5, 2.5, 2.0, 2e0 (N16-205: contract u8 rejects float syntax)
        assertCode("invalid_grid_columns", """{"version":1,"cardId":"c","root":{"type":"grid","id":"g","columns":0,"children":[]}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"grid","id":"g","columns":1,"children":[]}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"grid","id":"g","columns":4,"children":[]}}""")
        assertCode("invalid_grid_columns", """{"version":1,"cardId":"c","root":{"type":"grid","id":"g","columns":5,"children":[]}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","root":{"type":"grid","id":"g","columns":2.5,"children":[]}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","root":{"type":"grid","id":"g","columns":2.0,"children":[]}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","root":{"type":"grid","id":"g","columns":2e0,"children":[]}}""")

        // heading.level 0, 1, 3, 4, 1.0, 2e0 (N16-205: contract u8 rejects float syntax)
        assertCode("invalid_heading_level", """{"version":1,"cardId":"c","root":{"type":"heading","id":"h","text":"T","level":0}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"heading","id":"h","text":"T","level":1}}""")
        assertOk("""{"version":1,"cardId":"c","root":{"type":"heading","id":"h","text":"T","level":3}}""")
        assertCode("invalid_heading_level", """{"version":1,"cardId":"c","root":{"type":"heading","id":"h","text":"T","level":4}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","root":{"type":"heading","id":"h","text":"T","level":1.0}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","root":{"type":"heading","id":"h","text":"T","level":2e0}}""")

        // open_file.line 1.0, 2e0 (N16-205: contract u32 rejects float syntax)
        assertCode("invalid_schema", """{"version":1,"cardId":"c","intents":{"o":{"kind":"open_file","relativePath":"src/main.rs","line":1.0}},"root":{"type":"divider","id":"d"}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","intents":{"o":{"kind":"open_file","relativePath":"src/main.rs","line":2e0}},"root":{"type":"divider","id":"d"}}""")

        // progress value >= 0, max > 0
        assertOk("""{"version":1,"cardId":"c","root":{"type":"progress","id":"p","value":0,"max":1}}""")
        assertCode("invalid_progress", """{"version":1,"cardId":"c","root":{"type":"progress","id":"p","value":-0.1}}""")
        assertCode("invalid_progress", """{"version":1,"cardId":"c","root":{"type":"progress","id":"p","value":1,"max":0}}""")
        assertCode("invalid_progress", """{"version":1,"cardId":"c","root":{"type":"progress","id":"p","value":1,"max":-5}}""")

        // slider min < max and step > 0
        assertOk("""{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"S","stateKey":"k","min":-5,"max":5,"step":0.5}}""")
        assertCode("invalid_slider_range", """{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"S","stateKey":"k","min":5,"max":5}}""")
        assertCode("invalid_slider_range", """{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"S","stateKey":"k","min":6,"max":5}}""")
        assertCode("invalid_slider_step", """{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"S","stateKey":"k","min":0,"max":5,"step":0}}""")
        assertCode("invalid_slider_step", """{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"S","stateKey":"k","min":0,"max":5,"step":-1}}""")

        // unknown intent reference on button and text_input
        assertCode("unknown_intent", """{"version":1,"cardId":"c","root":{"type":"button","id":"b","label":"Go","intentId":"missing"}}""")
        assertCode("unknown_intent", """{"version":1,"cardId":"c","root":{"type":"text_input","id":"i","label":"L","stateKey":"k","submitIntentId":"missing"}}""")

        // set_state missing value vs explicit null
        assertOk("""{"version":1,"cardId":"c","intents":{"clr":{"kind":"set_state","stateKey":"k","value":null}},"root":{"type":"divider","id":"d"}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","intents":{"clr":{"kind":"set_state","stateKey":"k"}},"root":{"type":"divider","id":"d"}}""")
    }

    @Test
    fun rejectsEveryBadEnumUnknownTypesAndUnsupportedVersions() {
        val badEnums = listOf(
            "direction" to """{"version":1,"cardId":"c","root":{"type":"stack","id":"s","direction":"diagonal","children":[]}}""",
            "spacing" to """{"version":1,"cardId":"c","root":{"type":"spacer","id":"s","size":"huge"}}""",
            "align" to """{"version":1,"cardId":"c","root":{"type":"stack","id":"s","align":"baseline","children":[]}}""",
            "justify" to """{"version":1,"cardId":"c","root":{"type":"stack","id":"s","justify":"around","children":[]}}""",
            "tone" to """{"version":1,"cardId":"c","root":{"type":"badge","id":"b","label":"B","tone":"warning"}}""",
            "textStyle" to """{"version":1,"cardId":"c","root":{"type":"text","id":"t","text":"T","style":"italic"}}""",
            "listStyle" to """{"version":1,"cardId":"c","root":{"type":"list","id":"l","style":"numbered","items":[]}}""",
            "buttonVariant" to """{"version":1,"cardId":"c","intents":{"a":{"kind":"dismiss"}},"root":{"type":"button","id":"b","label":"B","intentId":"a","variant":"link"}}""",
            "conditionOp" to """{"version":1,"cardId":"c","bindings":[{"kind":"visibility","nodeId":"d","stateKey":"k","op":"contains"}],"root":{"type":"divider","id":"d"}}""",
            "computedOp" to """{"version":1,"cardId":"c","bindings":[{"kind":"computed","targetKey":"t","op":"eval","sourceKeys":["a"]}],"root":{"type":"divider","id":"d"}}""",
        )
        for ((name, payload) in badEnums) {
            assertCode("invalid_schema", payload, "bad enum $name")
        }

        assertCode("invalid_schema", """{"version":1,"cardId":"c","root":{"type":"iframe","id":"x"}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","intents":{"x":{"kind":"exec_shell"}},"root":{"type":"divider","id":"d"}}""")
        assertCode("invalid_schema", """{"version":1,"cardId":"c","bindings":[{"kind":"eval_js","nodeId":"d"}],"root":{"type":"divider","id":"d"}}""")

        for ((badVersion, code) in listOf("0", "2").map { it to "unsupported_version" } +
            listOf("\"1\"", "1.0", "1e0", "2e0", "null").map { it to "invalid_schema" }) {
            assertCode(code, """{"version":$badVersion,"cardId":"c","root":{"type":"divider","id":"d"}}""", "version=$badVersion")
        }
        assertCode("invalid_schema", """{"cardId":"c","root":{"type":"divider","id":"d"}}""", "missing version")
    }

    private fun assertOk(json: String) {
        val result = parseGenUiCard(json)
        assertTrue("Expected Ok, got $result", result is GenUiParseResult.Ok)
    }

    private fun assertCode(expectedCode: String, json: String, label: String = expectedCode) {
        val result = parseGenUiCard(json)
        assertTrue("Expected Failure($expectedCode) for $label, got $result", result is GenUiParseResult.Failure)
        assertEquals(label, expectedCode, (result as GenUiParseResult.Failure).code)
    }

    private fun q(s: String): String = "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"") + "\""
}
