package si.goat.mobile.features.richcontent.genui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * Conformance tests porting every case of:
 * - RN: `packages/goat2-client/src/genui/genui.test.ts`
 * - Rust: `crates/goat2-contracts/src/genui/tests.rs`
 * plus complete runtime coverage for state reducer, 3-pass binding evaluator,
 * template interpolation, and all 8 typed intents.
 */
class GenUiConformanceTest {

    private fun fullCardJson(
        titleOverride: String? = null,
        subtitleOverride: String? = null,
        openPath: String = "crates/goat2-contracts/src/genui.rs",
        openLine: Int? = 12,
    ): String {
        val titleJson = if (titleOverride != null) jsonStr(titleOverride) else "\"Release Gate\""
        val subtitleJson = if (subtitleOverride != null) jsonStr(subtitleOverride) else "\"Declarative zero-egress card\""
        val linePart = if (openLine != null) ""","line":$openLine""" else ""
        return """
        {
          "version": 1,
          "cardId": "release-gate",
          "title": $titleJson,
          "subtitle": $subtitleJson,
          "dismissible": true,
          "initialState": {
            "env": "staging",
            "retries": 2,
            "approved": true,
            "notes": "Ready for canary",
            "activeTab": "controls"
          },
          "bindings": [
            {"kind":"value","nodeId":"inp-notes","stateKey":"notes","defaultValue":""},
            {"kind":"visibility","nodeId":"cal-note","stateKey":"approved","op":"truthy"},
            {"kind":"disabled","nodeId":"btn-send","stateKey":"approved","op":"falsy"},
            {"kind":"text_template","nodeId":"txt-summary","template":"Env {{env}} (retries={{retries}}, total={{total}})"},
            {"kind":"computed","targetKey":"total","op":"sum","sourceKeys":["retries"]}
          ],
          "intents": {
            "send": {"kind":"send_prompt","promptTemplate":"Deploy to {{env}} with {{retries}} retries: {{notes}}"},
            "submit": {"kind":"submit_form","title":"Release approval","fields":["env","approved","retries"]},
            "setProd": {"kind":"set_state","stateKey":"env","value":"production"},
            "reset": {"kind":"reset_state"},
            "copy": {"kind":"copy_text","textTemplate":"ENV={{env}} RETRIES={{retries}}"},
            "open": {"kind":"open_file","relativePath":${jsonStr(openPath)}$linePart},
            "propose": {"kind":"run_command_proposal","commandTemplate":"pnpm --filter @goat2/client test","rationale":"Run unit tests"},
            "dismiss": {"kind":"dismiss"}
          },
          "root": {
            "type": "stack",
            "id": "root",
            "direction": "vertical",
            "gap": "default",
            "children": [
              {"type":"heading","id":"h-1","text":"Checks","level":2},
              {"type":"text","id":"txt-summary","text":"Placeholder","style":"body","tone":"neutral"},
              {"type":"badge","id":"b-1","label":"Zero egress","tone":"info"},
              {
                "type": "grid",
                "id": "g-1",
                "columns": 2,
                "gap": "compact",
                "children": [
                  {"type":"metric","id":"m-1","label":"Nodes","value":"22","delta":"+22","unit":"types"},
                  {"type":"progress","id":"p-1","value":80,"max":100,"label":"Readiness"}
                ]
              },
              {"type":"divider","id":"d-1","label":"Details"},
              {"type":"spacer","id":"s-1","size":"compact"},
              {
                "type": "section",
                "id": "sec-1",
                "title": "Inspection",
                "collapsible": true,
                "defaultCollapsed": false,
                "children": [
                  {"type":"key_value","id":"kv-1","items":[{"key":"Protocol","value":"v1","mono":true}]},
                  {
                    "type": "table",
                    "id": "t-1",
                    "caption": "Gate results",
                    "columns": [
                      {"key":"gate","label":"Gate","align":"start"},
                      {"key":"ms","label":"ms","align":"end","numeric":true}
                    ],
                    "rows": [["contracts","42"]]
                  },
                  {"type":"code","id":"c-1","language":"bash","code":"cargo test -p goat2-contracts","copyable":true},
                  {"type":"callout","id":"cal-note","title":"CSP Safe","body":"No iframe or remote requests.","tone":"neutral"},
                  {"type":"list","id":"l-1","style":"checklist","items":[{"text":"Bindings verified","checked":true}]}
                ]
              },
              {
                "type": "tabs",
                "id": "tabs-1",
                "stateKey": "activeTab",
                "tabs": [
                  {
                    "id": "controls",
                    "label": "Controls",
                    "children": [
                      {"type":"text_input","id":"inp-notes","label":"Notes","stateKey":"notes","placeholder":"Add notes","submitIntentId":"send"},
                      {
                        "type": "select",
                        "id": "sel-env",
                        "label": "Environment",
                        "stateKey": "env",
                        "options": [
                          {"value":"staging","label":"Staging"},
                          {"value":"production","label":"Production"}
                        ]
                      },
                      {"type":"toggle","id":"tog-app","label":"Approved","stateKey":"approved","description":"Allow dispatch"},
                      {"type":"slider","id":"sld-ret","label":"Retries","stateKey":"retries","min":0,"max":5,"step":1,"unit":"x"},
                      {
                        "type": "radio_group",
                        "id": "rad-env",
                        "label": "Track",
                        "stateKey": "env",
                        "options": [{"value":"staging","label":"Staging","description":"Default"}]
                      },
                      {"type":"button","id":"btn-send","label":"Send","intentId":"send","variant":"primary"}
                    ]
                  }
                ]
              }
            ]
          }
        }
        """.trimIndent()
    }

    // RN genui.test.ts: "caps card source by UTF-8 bytes rather than UTF-16 code units"
    @Test
    fun capsCardSourceByUtf8BytesRatherThanUtf16CodeUnits() {
        val raw = """{"version":1,"cardId":"utf8-cap","title":"${"가".repeat(22_000)}","root":{"type":"divider","id":"divider"}}"""
        assertTrue(raw.length < MAX_CARD_BYTES)
        assertTrue(raw.encodeToByteArray().size > MAX_CARD_BYTES)
        val result = parseGenUiCard(raw)
        assertTrue(result is GenUiParseResult.Failure)
        val failure = result as GenUiParseResult.Failure
        assertEquals("payload_too_large", failure.code)
        assertFalse(failure.incomplete)
    }

    // RN genui.test.ts: "parses all 22 node types, 5 state bindings, and 8 typed intents"
    // Rust tests.rs: "validates_and_roundtrips_all_22_nodes_5_bindings_8_intents"
    @Test
    fun parsesAll22NodeTypes5StateBindingsAnd8TypedIntents() {
        val parsed = parseGenUiCard(fullCardJson())
        assertTrue("Expected Ok, got $parsed", parsed is GenUiParseResult.Ok)
        val spec = (parsed as GenUiParseResult.Ok).spec
        assertEquals(GENUI_STATE_BINDING_COUNT, spec.bindings.size)
        assertEquals(GENUI_INTENT_KIND_COUNT, spec.intents.size)
        assertEquals(1, spec.version)
        assertEquals("release-gate", spec.cardId)
        assertEquals("Release Gate", spec.title)
        assertEquals("Declarative zero-egress card", spec.subtitle)
        assertEquals(true, spec.dismissible)
        val nodeTypes = collectNodeTypes(spec.root)
        assertEquals(GENUI_NODE_TYPE_COUNT, nodeTypes.size)

        // Roundtrip the all-features card through the serde-matching test writer
        val encoded = GenUiTestJsonWriter.writeCard(spec)
        val reparsed = parseGenUiCard(encoded)
        assertEquals(parsed, reparsed)
        assertJsonStructurallyEqual("fullCardJson", parseStrictGenUiJson(fullCardJson()), parseStrictGenUiJson(encoded))
    }

    // RN genui.test.ts: "evaluates all 5 bindings and resolves all 8 typed intents deterministically"
    @Test
    fun evaluatesAll5BindingsAndResolvesAll8TypedIntentsDeterministically() {
        val parsed = parseGenUiCard(fullCardJson()) as GenUiParseResult.Ok
        var state = createGenUiCardState(parsed.spec)
        var evaluated = evaluateGenUiBindings(parsed.spec, state)
        assertEquals(GenUiStateValue.Number(2.0), evaluated.values["total"])
        assertFalse(evaluated.hiddenNodeIds.contains("cal-note"))
        assertFalse(evaluated.disabledNodeIds.contains("btn-send"))
        assertEquals("Env staging (retries=2, total=2)", evaluated.textOverrides["txt-summary"])
        assertEquals("notes", evaluated.valueKeyByNodeId["inp-notes"])

        state = reduceGenUiCardState(parsed.spec, state, GenUiStateAction.Set("approved", GenUiStateValue.Bool(false)))
        evaluated = evaluateGenUiBindings(parsed.spec, state)
        assertTrue(evaluated.hiddenNodeIds.contains("cal-note"))
        assertTrue(evaluated.disabledNodeIds.contains("btn-send"))

        assertEquals(
            GenUiResolvedIntent.SendPrompt("Deploy to staging with 2 retries: Ready for canary"),
            resolveGenUiIntent("send", parsed.spec, state),
        )
        assertEquals(
            GenUiResolvedIntent.SubmitForm(
                title = "Release approval",
                payload = mapOf(
                    "env" to GenUiStateValue.Str("staging"),
                    "approved" to GenUiStateValue.Bool(false),
                    "retries" to GenUiStateValue.Number(2.0),
                ),
                summaryText = "Release approval\n- env: staging\n- approved: false\n- retries: 2",
            ),
            resolveGenUiIntent("submit", parsed.spec, state),
        )
        assertEquals(
            GenUiResolvedIntent.SetState("env", GenUiStateValue.Str("production")),
            resolveGenUiIntent("setProd", parsed.spec, state),
        )
        assertEquals(GenUiResolvedIntent.ResetState, resolveGenUiIntent("reset", parsed.spec, state))
        assertEquals(
            GenUiResolvedIntent.CopyText("ENV=staging RETRIES=2"),
            resolveGenUiIntent("copy", parsed.spec, state),
        )
        assertEquals(
            GenUiResolvedIntent.OpenFile("crates/goat2-contracts/src/genui.rs", 12),
            resolveGenUiIntent("open", parsed.spec, state),
        )
        assertEquals(
            GenUiResolvedIntent.RunCommandProposal("pnpm --filter @goat2/client test", "Run unit tests"),
            resolveGenUiIntent("propose", parsed.spec, state),
        )
        assertEquals(GenUiResolvedIntent.Dismiss, resolveGenUiIntent("dismiss", parsed.spec, state))
    }

    // RN genui.test.ts: "blocks zero-egress violations, script/CSS injection, path traversal, and prototype pollution"
    // Rust tests.rs: "rejects_egress_scripts_path_traversal_and_prototype_pollution"
    @Test
    fun blocksZeroEgressScriptCssPathTraversalAndPrototypePollution() {
        val httpsUrl = parseGenUiCard(fullCardJson(titleOverride = "Load https://evil.example/a.png"))
        assertEquals("egress_or_script_blocked", (httpsUrl as GenUiParseResult.Failure).code)

        val scriptTag = parseGenUiCard(fullCardJson(subtitleOverride = "<script>alert(1)</script>"))
        assertEquals("egress_or_script_blocked", (scriptTag as GenUiParseResult.Failure).code)

        val cssUrl = parseGenUiCard(fullCardJson(subtitleOverride = "background: url(x)"))
        assertEquals("egress_or_script_blocked", (cssUrl as GenUiParseResult.Failure).code)

        val traversal1 = parseGenUiCard(fullCardJson(openPath = "../../etc/passwd"))
        assertEquals("unsafe_path", (traversal1 as GenUiParseResult.Failure).code)

        val traversal2 = parseGenUiCard(fullCardJson(openPath = "../etc/passwd"))
        assertEquals("unsafe_path", (traversal2 as GenUiParseResult.Failure).code)

        val absPath = parseGenUiCard(fullCardJson(openPath = "/etc/passwd"))
        assertEquals("unsafe_path", (absPath as GenUiParseResult.Failure).code)

        for (relativePath in listOf("~/Documents/example.txt", "~", "~other/notes.md")) {
            val home = parseGenUiCard(fullCardJson(openPath = relativePath))
            assertTrue("Expected failure for $relativePath", home is GenUiParseResult.Failure)
            assertEquals("unsafe_path", (home as GenUiParseResult.Failure).code)
        }

        val proto = parseGenUiCard("""{"version":1,"cardId":"c1","initialState":{"__proto__":true},"root":{"type":"divider","id":"d1"}}""")
        assertEquals("forbidden_key", (proto as GenUiParseResult.Failure).code)
    }

    // RN genui.test.ts: "marks incomplete streaming JSON cleanly without throwing"
    @Test
    fun marksIncompleteStreamingJsonCleanlyWithoutThrowing() {
        val partial = parseGenUiCard("""{"version":1,"cardId":"stream"""", streaming = true)
        assertTrue(partial is GenUiParseResult.Failure)
        val failure = partial as GenUiParseResult.Failure
        assertEquals("invalid_json", failure.code)
        assertTrue(failure.incomplete)

        val partialFinal = parseGenUiCard("""{"version":1,"cardId":"stream"""", streaming = false)
        assertFalse((partialFinal as GenUiParseResult.Failure).incomplete)

        val emptyStreaming = parseGenUiCard("   ", streaming = true)
        val emptyFailure = emptyStreaming as GenUiParseResult.Failure
        assertEquals("empty", emptyFailure.code)
        assertTrue(emptyFailure.incomplete)
    }

    // RN genui.test.ts: "accepts null optional fields matching Rust serde and JSON schema", minus
    // initialState and bindings: Rust deserializes those as non-optional collections and rejects null
    // (see rejectsExplicitNullCollectionsTheRustContractRejects).
    @Test
    fun acceptsNullOptionalFieldsMatchingRustSerdeAndJsonSchema() {
        val raw = """
        {
          "version": 1,
          "cardId": "null_opts",
          "title": null,
          "subtitle": null,
          "dismissible": null,
          "intents": {
            "open": {"kind":"open_file","relativePath":"src/index.ts","line":null}
          },
          "root": {
            "type": "stack",
            "id": "root",
            "direction": null,
            "gap": null,
            "children": [
              {"type":"heading","id":"h1","text":"Hello","level":null},
              {"type":"code","id":"c1","code":"echo ok","language":null,"copyable":null}
            ]
          }
        }
        """.trimIndent()
        val parsed = parseGenUiCard(raw)
        assertTrue("Expected Ok, got $parsed", parsed is GenUiParseResult.Ok)
    }

    // Contract rule (N16-203, Rust mod.rs:64-69): initial_state, bindings, and intents are non-Option
    // BTreeMap/Vec with #[serde(default)], so an absent field is empty and an explicit null fails.
    @Test
    fun rejectsExplicitNullCollectionsTheRustContractRejects() {
        val root = """"root":{"id":"r","type":"divider"}"""
        val absent = parseGenUiCard("""{"version":1,"cardId":"c",$root}""")
        assertTrue("Expected Ok, got $absent", absent is GenUiParseResult.Ok)
        for ((field, code) in listOf(
            "initialState" to "invalid_state",
            "intents" to "invalid_intents",
            "bindings" to "too_many_bindings",
        )) {
            val parsed = parseGenUiCard("""{"version":1,"cardId":"c",$root,"$field":null}""")
            assertTrue("$field:null must be rejected, got $parsed", parsed is GenUiParseResult.Failure)
            assertEquals(field, code, (parsed as GenUiParseResult.Failure).code)
        }
    }

    // RN genui.test.ts: "allows // code comments while blocking protocol-relative URLs"
    // Rust tests.rs: "code_comments_allowed_while_protocol_relative_urls_blocked"
    @Test
    fun allowsDoubleSlashCodeCommentsWhileBlockingProtocolRelativeUrls() {
        val withComment = parseGenUiCard(
            """{"version":1,"cardId":"code_comment","root":{"type":"code","id":"c1","language":"ts","code":"// leading comment\nconst n = 42; // trailing comment"}}""",
        )
        assertTrue("Expected Ok, got $withComment", withComment is GenUiParseResult.Ok)

        val rustComment = parseGenUiCard(
            """{"version":1,"cardId":"rust_comment","root":{"type":"code","id":"snippet","language":"rust","copyable":true,"code":"// safe comment\nlet x = 1; // inline comment"}}""",
        )
        assertTrue("Expected Ok, got $rustComment", rustComment is GenUiParseResult.Ok)

        val protoRel1 = parseGenUiCard(
            """{"version":1,"cardId":"proto_rel","title":"Load //evil.example/pixel.png","root":{"type":"divider","id":"d1"}}""",
        )
        assertEquals("egress_or_script_blocked", (protoRel1 as GenUiParseResult.Failure).code)

        val protoRel2 = parseGenUiCard(fullCardJson(titleOverride = "Fetch //evil.example/track.gif"))
        assertEquals("egress_or_script_blocked", (protoRel2 as GenUiParseResult.Failure).code)
    }

    // Rust tests.rs: "open_file_line_bounds_match_ts_validator"
    @Test
    fun openFileLineBoundsMatchTsValidator() {
        val badZero = parseGenUiCard(fullCardJson(openPath = "src/main.rs", openLine = 0))
        assertEquals("invalid_line", (badZero as GenUiParseResult.Failure).code)

        val badHuge = parseGenUiCard(fullCardJson(openPath = "src/main.rs", openLine = 1_000_001))
        assertEquals("invalid_line", (badHuge as GenUiParseResult.Failure).code)

        val validMin = parseGenUiCard(fullCardJson(openPath = "src/main.rs", openLine = 1))
        assertTrue(validMin is GenUiParseResult.Ok)

        val validMax = parseGenUiCard(fullCardJson(openPath = "src/main.rs", openLine = 1_000_000))
        assertTrue(validMax is GenUiParseResult.Ok)
    }

    // Rust tests.rs: "genui_relative_path_refuses_home_folder_paths"
    @Test
    fun genUiRelativePathRefusesHomeFolderPaths() {
        for (path in listOf("~/Documents/example.txt", "~", "~other/notes.md")) {
            try {
                validateGenUiRelativePath(path)
                fail("Expected rejection for $path")
            } catch (e: GenUiValidationException) {
                assertEquals("unsafe_path", e.code)
            }
        }
        assertEquals("docs/~draft.md", validateGenUiRelativePath("docs/~draft.md"))
    }

    @Test
    fun runtimeHandlesAllComputedOpsConditionsReducerActionsTemplatesAndOpenFileRevalidation() {
        val spec = GenUiCardSpec(
            version = 1,
            cardId = "runtime-all",
            root = GenUiNode.Divider(id = "d1"),
            initialState = mapOf(
                "a" to GenUiStateValue.Number(10.0),
                "b" to GenUiStateValue.Str("2.5"),
                "tags" to GenUiStateValue.StringList(listOf("alpha", "beta")),
                "empty" to GenUiStateValue.Str("   "),
                "flag" to GenUiStateValue.Bool(false),
                "nil" to GenUiStateValue.Null,
            ),
            bindings = listOf(
                GenUiStateBinding.Value(nodeId = "n-seed", stateKey = "seeded", defaultValue = GenUiStateValue.Str("default-val")),
                GenUiStateBinding.Value(nodeId = "n-exist", stateKey = "a", defaultValue = GenUiStateValue.Number(99.0)),
                GenUiStateBinding.Computed("c_count", GenUiComputedOp.COUNT, listOf("tags", "a", "empty", "flag", "nil")),
                GenUiStateBinding.Computed("c_sum", GenUiComputedOp.SUM, listOf("a", "b", "empty", "missing")),
                GenUiStateBinding.Computed("c_join_def", GenUiComputedOp.JOIN, listOf("tags", "nil", "missing", "seeded")),
                GenUiStateBinding.Computed("c_join_sep", GenUiComputedOp.JOIN, listOf("a", "b"), separator = " | "),
                GenUiStateBinding.Computed("c_not", GenUiComputedOp.NOT, listOf("flag")),
                GenUiStateBinding.Computed("c_eq", GenUiComputedOp.EQUALS, listOf("seeded", "seeded")),
                GenUiStateBinding.Computed("c_gt", GenUiComputedOp.GT, listOf("a", "b")),
                GenUiStateBinding.Computed("c_lt", GenUiComputedOp.LT, listOf("b", "a")),
                GenUiStateBinding.Visibility("n-eq-hide", "a", GenUiConditionOp.EQUALS, GenUiStateValue.Number(1.0)),
                GenUiStateBinding.Visibility("n-neq-show", "a", GenUiConditionOp.NOT_EQUALS, GenUiStateValue.Number(1.0)),
                GenUiStateBinding.Disabled("n-dis-eq", "seeded", GenUiConditionOp.EQUALS, GenUiStateValue.Str("default-val")),
                GenUiStateBinding.TextTemplate("n-tmpl", "sum={{ c_sum }} join={{c_join_def}}"),
            ),
            intents = mapOf(
                "submitNoTitle" to GenUiIntent.SubmitForm(title = null, fields = listOf("a", "missing", "tags")),
                "badOpen" to GenUiIntent.OpenFile(relativePath = "../escape.txt", line = null),
            ),
        )

        var state = createGenUiCardState(spec)
        assertEquals(GenUiStateValue.Str("default-val"), state.values["seeded"])
        assertEquals(GenUiStateValue.Number(10.0), state.values["a"])
        assertFalse(state.dismissed)

        val evaluated = evaluateGenUiBindings(spec, state)
        assertEquals(GenUiStateValue.Number(3.0), evaluated.values["c_count"])
        assertEquals(GenUiStateValue.Number(12.5), evaluated.values["c_sum"])
        assertEquals(GenUiStateValue.Str("alpha, beta, default-val"), evaluated.values["c_join_def"])
        assertEquals(GenUiStateValue.Str("10 | 2.5"), evaluated.values["c_join_sep"])
        assertEquals(GenUiStateValue.Bool(true), evaluated.values["c_not"])
        assertEquals(GenUiStateValue.Bool(true), evaluated.values["c_eq"])
        assertEquals(GenUiStateValue.Bool(true), evaluated.values["c_gt"])
        assertEquals(GenUiStateValue.Bool(true), evaluated.values["c_lt"])
        assertTrue(evaluated.hiddenNodeIds.contains("n-eq-hide"))
        assertFalse(evaluated.hiddenNodeIds.contains("n-neq-show"))
        assertTrue(evaluated.disabledNodeIds.contains("n-dis-eq"))
        assertEquals("sum=12.5 join=alpha, beta, default-val", evaluated.textOverrides["n-tmpl"])

        // Reducer: invalid key ignored, set updates, dismiss sets flag, reset restores initial
        val unchanged = reduceGenUiCardState(spec, state, GenUiStateAction.Set("__proto__", GenUiStateValue.Bool(true)))
        assertEquals(state, unchanged)
        state = reduceGenUiCardState(spec, state, GenUiStateAction.Set("a", GenUiStateValue.Number(42.0)))
        assertEquals(GenUiStateValue.Number(42.0), state.values["a"])
        state = reduceGenUiCardState(spec, state, GenUiStateAction.Dismiss)
        assertTrue(state.dismissed)
        state = reduceGenUiCardState(spec, state, GenUiStateAction.Reset)
        assertFalse(state.dismissed)
        assertEquals(GenUiStateValue.Number(10.0), state.values["a"])

        // submit_form without title and with missing field
        val submitted = resolveGenUiIntent("submitNoTitle", spec, state) as GenUiResolvedIntent.SubmitForm
        assertNull(submitted.title)
        assertEquals("- a: 10\n- missing: \n- tags: alpha, beta", submitted.summaryText)
        assertEquals(GenUiStateValue.Null, submitted.payload["missing"])

        // unknown or forbidden intent id returns null
        assertNull(resolveGenUiIntent("nonexistent", spec, state))
        assertNull(resolveGenUiIntent("__proto__", spec, state))

        // open_file re-validates path at resolution time
        try {
            resolveGenUiIntent("badOpen", spec, state)
            fail("Expected unsafe_path exception on open_file resolution")
        } catch (e: GenUiValidationException) {
            assertEquals("unsafe_path", e.code)
        }

        // Template interpolation strips control chars (except \t \n \r) and caps at 8,192 chars
        val dirty = interpolateGenUiTemplate(
            "A\u0000B\u0007C\tD\nE\rF\u007f{{k}}",
            mapOf("k" to GenUiStateValue.Str("x\u0001y\u001bz")),
        )
        assertEquals("ABC\tD\nE\rFxyz", dirty)

        val huge = interpolateGenUiTemplate(
            "{{a}}{{a}}{{a}}",
            mapOf("a" to GenUiStateValue.Str("z".repeat(4_000))),
        )
        assertEquals(8_192, huge.length)
    }

    private fun collectNodeTypes(node: GenUiNode): Set<String> {
        val out = mutableSetOf<String>()
        fun walk(n: GenUiNode) {
            out.add(n::class.simpleName ?: "unknown")
            when (n) {
                is GenUiNode.Stack -> n.children.forEach(::walk)
                is GenUiNode.Grid -> n.children.forEach(::walk)
                is GenUiNode.Section -> n.children.forEach(::walk)
                is GenUiNode.Tabs -> n.tabs.forEach { it.children.forEach(::walk) }
                else -> Unit
            }
        }
        walk(node)
        return out
    }

    private fun jsonStr(value: String): String {
        val sb = StringBuilder(value.length + 2)
        sb.append('"')
        for (ch in value) {
            when (ch) {
                '"' -> sb.append("\\\"")
                '\\' -> sb.append("\\\\")
                '\n' -> sb.append("\\n")
                '\r' -> sb.append("\\r")
                '\t' -> sb.append("\\t")
                else -> sb.append(ch)
            }
        }
        sb.append('"')
        return sb.toString()
    }
}
