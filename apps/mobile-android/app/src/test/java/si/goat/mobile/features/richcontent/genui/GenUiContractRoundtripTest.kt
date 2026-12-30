package si.goat.mobile.features.richcontent.genui

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Contract golden-fixture and roundtrip conformance tests ported from:
 * - `crates/goat2-contracts/tests/roundtrip.rs` (`genui_card_spec`, `genui_node`,
 *   `genui_state_binding`, `genui_intent`)
 * - `crates/goat2-contracts/src/genui/tests.rs` (`validates_and_roundtrips_all_22_nodes_5_bindings_8_intents`)
 *
 * Golden fixture JSON files under `app/src/test/resources/genui/fixtures/<root>/basic.json`
 * are byte-for-byte copies of `origin/goat2` commit `5f774cf45e`.
 *
 * Note: JSON Schema conformance from `roundtrip.rs` is not portable to pure Kotlin/JVM
 * without a JSON Schema engine and is not tested here.
 */
class GenUiContractRoundtripTest {

    private fun resolveFixturesDir(): File {
        val candidates = listOf(
            File("src/test/resources/genui/fixtures"),
            File("app/src/test/resources/genui/fixtures"),
            File("apps/mobile-android/app/src/test/resources/genui/fixtures"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate GenUI fixtures dir from user.dir=${System.getProperty("user.dir")}")
    }

    private fun readFixture(root: String): String {
        val file = File(resolveFixturesDir(), "$root/basic.json")
        assertTrue("Missing fixture at ${file.path}", file.isFile)
        return file.readText(Charsets.UTF_8)
    }

    private fun decode(fields: String): GenUiCardSpec =
        decodeGenUiCard(parseStrictGenUiJson("""{"version":1,"cardId":"c",$fields}""") as GenUiJsonValue.Obj)

    @Test
    fun roundtripsGoldenGenUiCardSpecFixture() {
        val raw = readFixture("genui_card_spec")
        val parsed = parseGenUiCard(raw)
        assertTrue("Expected Ok for genui_card_spec/basic.json, got $parsed", parsed is GenUiParseResult.Ok)
        val spec = (parsed as GenUiParseResult.Ok).spec
        val encoded = GenUiTestJsonWriter.writeCard(spec)
        assertJsonStructurallyEqual("genui_card_spec/basic.json", parseStrictGenUiJson(raw), parseStrictGenUiJson(encoded))
        val reparsed = parseGenUiCard(encoded)
        assertEquals(parsed, reparsed)
    }

    @Test
    fun roundtripsGoldenGenUiNodeFixture() {
        val raw = readFixture("genui_node")
        val parsed = decode(""""root":$raw""").root
        val encoded = GenUiTestJsonWriter.writeNode(parsed)
        assertJsonStructurallyEqual("genui_node/basic.json", parseStrictGenUiJson(raw), parseStrictGenUiJson(encoded))
    }

    @Test
    fun roundtripsGoldenGenUiStateBindingFixture() {
        val raw = readFixture("genui_state_binding")
        val parsed = decode(""""root":{"type":"divider","id":"d"},"bindings":[$raw]""").bindings.single()
        val encoded = GenUiTestJsonWriter.writeBinding(parsed)
        assertJsonStructurallyEqual(
            "genui_state_binding/basic.json",
            parseStrictGenUiJson(raw),
            parseStrictGenUiJson(encoded),
        )
    }

    @Test
    fun roundtripsGoldenGenUiIntentFixture() {
        val raw = readFixture("genui_intent")
        val parsed = decode(""""root":{"type":"divider","id":"d"},"intents":{"i":$raw}""").intents.getValue("i")
        val encoded = GenUiTestJsonWriter.writeIntent(parsed)
        assertJsonStructurallyEqual(
            "genui_intent/basic.json",
            parseStrictGenUiJson(raw),
            parseStrictGenUiJson(encoded),
        )
    }

    @Test
    fun roundtripsAll22Nodes5BindingsAnd8IntentsCard() {
        val card = sampleAllFeaturesCard()
        assertEquals(5, card.bindings.size)
        assertEquals(8, card.intents.size)
        val encoded = GenUiTestJsonWriter.writeCard(card)
        val decoded = parseGenUiCard(encoded)
        assertTrue("Expected Ok for all-features card, got $decoded", decoded is GenUiParseResult.Ok)
        val decodedSpec = (decoded as GenUiParseResult.Ok).spec
        assertEquals(card, decodedSpec)
        val reencoded = GenUiTestJsonWriter.writeCard(decodedSpec)
        assertJsonStructurallyEqual(
            "all-features card",
            parseStrictGenUiJson(encoded),
            parseStrictGenUiJson(reencoded),
        )
    }

    @Test
    fun omitsEmptyCollectionsAndAbsentOptionalFieldsLikeSerdeSkipSerializingIf() {
        val minimalRaw = """{"version":1,"cardId":"minimal","root":{"type":"divider","id":"d1"}}"""
        val parsed = parseGenUiCard(minimalRaw) as GenUiParseResult.Ok
        val encoded = GenUiTestJsonWriter.writeCard(parsed.spec)
        assertJsonStructurallyEqual("minimal card", parseStrictGenUiJson(minimalRaw), parseStrictGenUiJson(encoded))
    }

    private fun sampleAllFeaturesCard(): GenUiCardSpec = GenUiCardSpec(
        version = GENUI_PROTOCOL_VERSION,
        cardId = "card-full-22",
        title = "Release Readiness",
        subtitle = "Interactive declarative card",
        dismissible = true,
        initialState = linkedMapOf(
            "query" to GenUiStateValue.Str("release"),
            "enabled" to GenUiStateValue.Bool(true),
            "count" to GenUiStateValue.Number(3.0),
            "env" to GenUiStateValue.Str("staging"),
            "tab" to GenUiStateValue.Str("overview"),
        ),
        bindings = listOf(
            GenUiStateBinding.Value(
                nodeId = "input-query",
                stateKey = "query",
                defaultValue = GenUiStateValue.Str(""),
            ),
            GenUiStateBinding.Visibility(
                nodeId = "callout-warn",
                stateKey = "enabled",
                op = GenUiConditionOp.TRUTHY,
                compareTo = null,
            ),
            GenUiStateBinding.Disabled(
                nodeId = "btn-send",
                stateKey = "enabled",
                op = GenUiConditionOp.FALSY,
                compareTo = null,
            ),
            GenUiStateBinding.TextTemplate(
                nodeId = "text-summary",
                template = "Target: {{env}} ({{count}})",
            ),
            GenUiStateBinding.Computed(
                targetKey = "total_items",
                op = GenUiComputedOp.COUNT,
                sourceKeys = listOf("query", "env"),
                separator = null,
            ),
        ),
        intents = linkedMapOf(
            "send" to GenUiIntent.SendPrompt("Run check for {{env}}"),
            "submit" to GenUiIntent.SubmitForm(title = "Deploy config", fields = listOf("env", "enabled")),
            "toggle_env" to GenUiIntent.SetState("env", GenUiStateValue.Str("prod")),
            "reset" to GenUiIntent.ResetState,
            "copy" to GenUiIntent.CopyText("env={{env}}"),
            "open" to GenUiIntent.OpenFile("crates/goat2-contracts/src/genui.rs", line = 1),
            "propose_cmd" to GenUiIntent.RunCommandProposal(
                commandTemplate = "cargo test -p goat2-contracts",
                rationale = "Verify contract tests",
            ),
            "dismiss" to GenUiIntent.Dismiss,
        ),
        root = GenUiNode.Stack(
            id = "root",
            direction = GenUiDirection.VERTICAL,
            gap = GenUiSpacing.DEFAULT,
            align = GenUiAlign.STRETCH,
            justify = GenUiJustify.START,
            wrap = false,
            children = listOf(
                GenUiNode.Heading(id = "h1", text = "Summary", level = 2),
                GenUiNode.Text(id = "text-summary", text = "Target", style = GenUiTextStyle.BODY, tone = GenUiTone.NEUTRAL),
                GenUiNode.Badge(id = "badge-1", label = "Ready", tone = GenUiTone.INFO),
                GenUiNode.Grid(
                    id = "grid-1",
                    columns = 2,
                    gap = GenUiSpacing.COMPACT,
                    children = listOf(
                        GenUiNode.Metric(id = "metric-1", label = "Suites", value = "22", delta = "+4", unit = "pass"),
                        GenUiNode.Progress(id = "prog-1", value = 75.0, max = 100.0, label = "Coverage"),
                    ),
                ),
                GenUiNode.Divider(id = "div-1", label = "Details"),
                GenUiNode.Spacer(id = "sp-1", size = GenUiSpacing.COMPACT),
                GenUiNode.Section(
                    id = "sec-1",
                    title = "Metadata",
                    collapsible = true,
                    defaultCollapsed = false,
                    children = listOf(
                        GenUiNode.KeyValue(
                            id = "kv-1",
                            items = listOf(GenUiKeyValueItem(key = "Crate", value = "goat2-contracts", mono = true)),
                        ),
                        GenUiNode.Table(
                            id = "tbl-1",
                            columns = listOf(
                                GenUiTableColumn(key = "name", label = "Check", align = GenUiAlign.START, numeric = false),
                                GenUiTableColumn(key = "ms", label = "Time", align = GenUiAlign.END, numeric = true),
                            ),
                            rows = listOf(listOf("contracts", "120")),
                            caption = "Gate timing",
                        ),
                        GenUiNode.Code(
                            id = "code-1",
                            code = "cargo test -p goat2-contracts",
                            language = "bash",
                            copyable = true,
                        ),
                        GenUiNode.Callout(
                            id = "callout-warn",
                            title = "Zero egress",
                            body = "Rendered natively without iframes or network calls.",
                            tone = GenUiTone.NEUTRAL,
                        ),
                        GenUiNode.ListNode(
                            id = "list-1",
                            style = GenUiListStyle.CHECKLIST,
                            items = listOf(GenUiListItem(text = "All 22 nodes validated", checked = true)),
                        ),
                    ),
                ),
                GenUiNode.Tabs(
                    id = "tabs-1",
                    stateKey = "tab",
                    tabs = listOf(
                        GenUiTabItem(
                            id = "overview",
                            label = "Controls",
                            children = listOf(
                                GenUiNode.TextInput(
                                    id = "input-query",
                                    label = "Notes",
                                    stateKey = "query",
                                    placeholder = "Enter notes",
                                    multiline = false,
                                    submitIntentId = "send",
                                ),
                                GenUiNode.Select(
                                    id = "sel-env",
                                    label = "Environment",
                                    stateKey = "env",
                                    options = listOf(
                                        GenUiSelectOption(value = "staging", label = "Staging"),
                                        GenUiSelectOption(value = "prod", label = "Production"),
                                    ),
                                ),
                                GenUiNode.Toggle(
                                    id = "tog-1",
                                    label = "Enable checks",
                                    stateKey = "enabled",
                                    description = "Require green gates",
                                ),
                                GenUiNode.Slider(
                                    id = "sld-1",
                                    label = "Retries",
                                    stateKey = "count",
                                    min = 0.0,
                                    max = 10.0,
                                    step = 1.0,
                                    unit = "x",
                                ),
                                GenUiNode.RadioGroup(
                                    id = "rad-1",
                                    label = "Mode",
                                    stateKey = "env",
                                    options = listOf(
                                        GenUiSelectOption(value = "staging", label = "Staging", description = "Safe default"),
                                    ),
                                ),
                                GenUiNode.Button(
                                    id = "btn-send",
                                    label = "Run Check",
                                    intentId = "send",
                                    variant = GenUiButtonVariant.PRIMARY,
                                    disabled = false,
                                ),
                            ),
                        ),
                    ),
                ),
            ),
        ),
    )
}
