package si.goat.mobile.features.richcontent.genui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * Trust-boundary tests for the strict JSON reader, forbidden keys, UTF-8 payload byte cap,
 * nesting depth, node count cap, and `validateGenUiRelativePath`.
 */
class GenUiTrustBoundaryTest {

    @Test
    fun rejectsMalformedJsonTrailingContentNulBytesDuplicateStructFieldsNonFiniteAndLoneSurrogates() {
        val cases = listOf(
            "{bad" to "invalid_json",
            """{"version":1,"cardId":"c","root":{"type":"divider","id":"d"}} trailing""" to "invalid_json",
            """{"version":1,"cardId":"c","root":{"type":"divider","id":"d"},}""" to "invalid_json",
            // Leading BOM and non-JSON whitespace rejected (serde_json::from_str)
            "\uFEFF" + """{"version":1,"cardId":"c","root":{"type":"divider","id":"d"}}""" to "invalid_json",
            "\u00A0" + """{"version":1,"cardId":"c","root":{"type":"divider","id":"d"}}""" to "invalid_json",
            // Raw NUL anywhere is invalid JSON (unescaped control char < 0x20)
            "{\"version\":1,\"cardId\":\"c\",\"title\":\"a\u0000b\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}" to "invalid_json",
            "{\"version\":1,\"cardId\":\"c\",\"extra\":\"a\u0000b\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}" to "invalid_json",
            // Escaped \u0000 in read fields rejected by field-specific validators
            """{"version":1,"cardId":"c","title":"a\u0000b","root":{"type":"divider","id":"d"}}""" to "invalid_control_char",
            """{"version":1,"cardId":"a\u0000b","root":{"type":"divider","id":"d"}}""" to "invalid_identifier",
            """{"version":1,"cardId":"c","root":{"type":"spacer","id":"d","size":"compact\u0000"}}""" to "invalid_enum",
            """{"version":1,"cardId":"c","intents":{"o":{"kind":"open_file","relativePath":"a\u0000b"}},"root":{"type":"divider","id":"d"}}""" to "invalid_path",
            // Duplicate known struct fields rejected (serde duplicate field)
            """{"version":1,"version":1,"cardId":"c","root":{"type":"divider","id":"d"}}""" to "duplicate_key",
            """{"version":1,"cardId":"c","root":{"type":"divider","id":"d","id":"d2"}}""" to "duplicate_key",
            """{"version":1,"cardId":"c","root":{"type":"divider","type":"divider","id":"d"}}""" to "duplicate_key",
            """{"version":1,"cardId":"c","intents":{"a":{"kind":"dismiss","kind":"dismiss"}},"root":{"type":"divider","id":"d"}}""" to "duplicate_key",
            """{"version":1,"cardId":"c","bindings":[{"kind":"text_template","nodeId":"d","template":"x","template":"y"}],"root":{"type":"divider","id":"d"}}""" to "duplicate_key",
            // Out-of-range numbers in read numeric fields fail with invalid_number
            """{"version":1,"cardId":"c","initialState":{"n":1e999},"root":{"type":"divider","id":"d"}}""" to "invalid_number",
            """{"version":1,"cardId":"c","root":{"type":"progress","id":"p","value":1e999}}""" to "invalid_number",
            """{"version":1,"cardId":"c","root":{"type":"progress","id":"p","value":1,"max":1e999}}""" to "invalid_number",
            """{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"S","stateKey":"k","min":0,"max":1e999}}""" to "invalid_number",
            """{"version":1,"cardId":"c","root":{"type":"slider","id":"s","label":"S","stateKey":"k","min":0,"max":5,"step":1e999}}""" to "invalid_number",
            """{"version":1e999,"cardId":"c","root":{"type":"divider","id":"d"}}""" to "invalid_number",
            """{"version":1,"cardId":"c","intents":{"o":{"kind":"open_file","relativePath":"a.rs","line":1e999}},"root":{"type":"divider","id":"d"}}""" to "invalid_number",
            // Lone surrogates (escaped and raw) in read strings or read map keys fail with invalid_json
            """{"version":1,"cardId":"c","title":"\uD800","root":{"type":"divider","id":"d"}}""" to "invalid_json",
            """{"version":1,"cardId":"c","title":"\uDC00","root":{"type":"divider","id":"d"}}""" to "invalid_json",
            "{\"version\":1,\"cardId\":\"c\",\"title\":\"\uD800\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}" to "invalid_json",
            """{"version":1,"cardId":"\uD800","root":{"type":"divider","id":"d"}}""" to "invalid_json",
            """{"version":1,"cardId":"c","initialState":{"\uD800":1},"root":{"type":"divider","id":"d"}}""" to "invalid_json",
            """{"version":1,"cardId":"c","intents":{"\uD800":{"kind":"dismiss"}},"root":{"type":"divider","id":"d"}}""" to "invalid_json",
            """{"version":1,"cardId":"c","intents":{"o":{"kind":"open_file","relativePath":"a\uD800b"}},"root":{"type":"divider","id":"d"}}""" to "invalid_json",
            "[]" to "invalid_root",
            "42" to "invalid_root",
            "null" to "invalid_root",
        )
        for ((json, expectedCode) in cases) {
            val result = parseGenUiCard(json)
            assertTrue("Expected failure for $json, got $result", result is GenUiParseResult.Failure)
            assertEquals("Wrong code for $json", expectedCode, (result as GenUiParseResult.Failure).code)
        }
    }

    @Test
    fun serdeLikeReaderIgnoresUnknownFieldContentAndKeepsLastDuplicateMapEntry() {
        // Unknown fields containing forbidden keys, duplicate keys, escaped NUL, lone surrogates
        // (escaped and raw), and out-of-range numbers are all ignored like serde_json.
        val unknownPayloads = listOf(
            """{"version":1,"cardId":"c","extra":1,"extra":2,"root":{"type":"divider","id":"d","u":"a","u":"b"}}""",
            """{"version":1,"cardId":"c","extra":"a\u0000b","x\u0000y":1,"root":{"type":"divider","id":"d"}}""",
            """{"version":1,"cardId":"c","extra":"\uD800","k\uDC00":["\uD800\u0041"],"root":{"type":"divider","id":"d"}}""",
            "{\"version\":1,\"cardId\":\"c\",\"extra\":\"\uD800\",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}",
            """{"version":1,"cardId":"c","extra":1e999,"nested":[-1e999,{"n":1e999}],"root":{"type":"divider","id":"d"}}""",
            """{"version":1,"cardId":"c","__proto__":1,"constructor":{"toString":1e999,"x":"\uD800"},"root":{"type":"divider","id":"d","prototype":true}}""",
            // Standard RFC 8259 whitespace around JSON is accepted
            " \t\r\n" + """{"version":1,"cardId":"c","root":{"type":"divider","id":"d"}}""" + "\r\n\t ",
        )
        for (json in unknownPayloads) {
            val res = parseGenUiCard(json)
            assertTrue("Expected Ok for serde-ignored unknown fields: $json, got $res", res is GenUiParseResult.Ok)
        }

        // Duplicate keys inside initialState and intents maps keep the last value (serde BTreeMap)
        val dupMaps = parseGenUiCard(
            """{"version":1,"cardId":"c","initialState":{"x":1,"x":2},"intents":{"a":{"kind":"dismiss"},"a":{"kind":"reset_state"}},"root":{"type":"divider","id":"d"}}""",
        )
        assertTrue("Expected Ok for duplicate map keys, got $dupMaps", dupMaps is GenUiParseResult.Ok)
        val spec = (dupMaps as GenUiParseResult.Ok).spec
        assertEquals(GenUiStateValue.Number(2.0), spec.initialState["x"])
        assertEquals(GenUiIntent.ResetState, spec.intents["a"])
    }

    @Test
    fun rejectsAllForbiddenKeysInIdentifiersAndMapKeysButIgnoresThemInUnknownFields() {
        val variants = listOf(
            "__proto__", "__PROTO__", "__Proto__",
            "constructor", "Constructor", "CONSTRUCTOR",
            "prototype", "Prototype", "PROTOTYPE",
            "tostring", "toString", "TOSTRING",
            "valueof", "valueOf", "VALUEOF",
            "hasownproperty", "hasOwnProperty", "HASOWNPROPERTY",
        )
        for (key in variants) {
            // Root and node unknown fields are ignored (serde struct behaviour)
            val rootKey = parseGenUiCard("""{"version":1,"cardId":"c","$key":1,"root":{"type":"divider","id":"d"}}""")
            assertTrue("root unknown key $key should be ignored, got $rootKey", rootKey is GenUiParseResult.Ok)

            val nodeKey = parseGenUiCard("""{"version":1,"cardId":"c","root":{"type":"divider","id":"d","$key":"x"}}""")
            assertTrue("node unknown key $key should be ignored, got $nodeKey", nodeKey is GenUiParseResult.Ok)

            // Map keys in initialState and intents are rejected (validate_identifier)
            val stateKey = parseGenUiCard("""{"version":1,"cardId":"c","initialState":{"$key":true},"root":{"type":"divider","id":"d"}}""")
            assertEquals("state key $key", "forbidden_key", (stateKey as GenUiParseResult.Failure).code)

            val intentKey = parseGenUiCard("""{"version":1,"cardId":"c","intents":{"$key":{"kind":"dismiss"}},"root":{"type":"divider","id":"d"}}""")
            assertEquals("intent key $key", "forbidden_key", (intentKey as GenUiParseResult.Failure).code)

            // Used as identifier value (cardId, node.id)
            val cardIdRes = parseGenUiCard("""{"version":1,"cardId":"$key","root":{"type":"divider","id":"d"}}""")
            assertEquals("cardId $key", "forbidden_key", (cardIdRes as GenUiParseResult.Failure).code)

            val nodeIdRes = parseGenUiCard("""{"version":1,"cardId":"c","root":{"type":"divider","id":"$key"}}""")
            assertEquals("nodeId $key", "forbidden_key", (nodeIdRes as GenUiParseResult.Failure).code)

            assertFalse("isValidGenUiIdentifier($key)", isValidGenUiIdentifier(key))
        }
    }

    @Test
    fun enforcesExactUtf8ByteCapAt65536And65537WithMultibyteText() {
        // Build a valid card whose UTF-8 byte size is tuned with 3-byte Korean characters (`가`)
        // across multiple key_value items (so each string stays well under 4,096 chars).
        fun buildPayloadWithExtraBytes(targetTotalBytes: Int): String {
            val prefix = """{"version":1,"cardId":"cap","root":{"type":"key_value","id":"kv","items":["""
            val suffix = """]}}"""
            val itemOverhead = """{"key":"k00","value":""},""".encodeToByteArray().size
            val items = mutableListOf<String>()
            var idx = 0
            // Fill with multibyte 3-byte chars (`가`) chunks of 1000 chars = 3000 UTF-8 bytes each
            while (true) {
                val commasSoFar = if (items.isEmpty()) 0 else items.size - 1
                val baseLen = prefix.encodeToByteArray().size + suffix.encodeToByteArray().size +
                    items.sumOf { it.encodeToByteArray().size } + commasSoFar
                val remaining = targetTotalBytes - baseLen
                if (remaining <= 3_100) {
                    // Add final item with exact remaining bytes (using `가` + ASCII `a` padding)
                    val k = "k%02d".format(idx)
                    val shell = """{"key":"$k","value":""}"""
                    val comma = if (items.isEmpty()) 0 else 1
                    val need = remaining - shell.encodeToByteArray().size - comma
                    val hanCount = need / 3
                    val asciiPad = need % 3
                    val v = "가".repeat(hanCount) + "a".repeat(asciiPad)
                    items.add("""{"key":"$k","value":"$v"}""")
                    break
                }
                val k = "k%02d".format(idx)
                items.add("""{"key":"$k","value":"${"가".repeat(1_000)}"}""")
                idx += 1
            }
            return prefix + items.joinToString(",") + suffix
        }

        val exact65536 = buildPayloadWithExtraBytes(65_536)
        assertEquals(65_536, exact65536.encodeToByteArray().size)
        assertTrue("Expected UTF-16 length < 65536", exact65536.length < 65_536)
        val okResult = parseGenUiCard(exact65536)
        assertTrue("Expected 65,536 UTF-8 bytes to pass, got $okResult", okResult is GenUiParseResult.Ok)

        val over65537 = buildPayloadWithExtraBytes(65_537)
        assertEquals(65_537, over65537.encodeToByteArray().size)
        assertTrue("Expected UTF-16 length < 65536", over65537.length < 65_536)
        val failResult = parseGenUiCard(over65537)
        assertEquals("payload_too_large", (failResult as GenUiParseResult.Failure).code)
    }

    @Test
    fun enforcesNodeNestingDepthAt8AndRejects9AndJsonReaderDepthAt128AndRejects129() {
        fun nestedStack(depth: Int): String {
            var inner = """{"type":"divider","id":"leaf"}"""
            for (d in depth - 1 downTo 1) {
                inner = """{"type":"stack","id":"s$d","children":[$inner]}"""
            }
            return """{"version":1,"cardId":"depth-$depth","root":$inner}"""
        }

        val depth8 = parseGenUiCard(nestedStack(8))
        assertTrue("Expected node depth 8 to pass, got $depth8", depth8 is GenUiParseResult.Ok)

        val depth9 = parseGenUiCard(nestedStack(9))
        assertEquals("max_depth_exceeded", (depth9 as GenUiParseResult.Failure).code)

        // Nested tabs (deepest valid JSON container structure: 7 tabs + leaf table = node depth 8, JSON depth 32)
        fun nestedTabs(depth: Int): String {
            var inner = """{"type":"table","id":"leaf","columns":[{"key":"a","label":"A"}],"rows":[["1"]]}"""
            for (d in depth - 1 downTo 1) {
                inner = """{"type":"tabs","id":"t$d","tabs":[{"id":"p$d","label":"P$d","children":[$inner]}]}"""
            }
            return """{"version":1,"cardId":"tabs-depth-$depth","root":$inner}"""
        }
        val tabsDepth8 = parseGenUiCard(nestedTabs(8))
        assertTrue("Expected nested tabs depth 8 to pass, got $tabsDepth8", tabsDepth8 is GenUiParseResult.Ok)
        val tabsDepth9 = parseGenUiCard(nestedTabs(9))
        assertEquals("max_depth_exceeded", (tabsDepth9 as GenUiParseResult.Failure).code)

        // JSON container nesting bound matches serde_json's recursion limit: 128 vs 129
        assertEquals(128, MAX_JSON_DEPTH)
        val json128 = "[".repeat(128) + "]".repeat(128)
        val parsed128 = parseStrictGenUiJson(json128)
        assertTrue(parsed128 is GenUiJsonValue.Arr)

        // Depth 128 inside an unknown field of a valid card (1 root object + 127 nested arrays = 128)
        val deepUnknown128 = """{"version":1,"cardId":"c","extra":${"[".repeat(127)}${"]".repeat(127)},"root":{"type":"divider","id":"d"}}"""
        assertTrue("Expected depth 128 unknown field to pass", parseGenUiCard(deepUnknown128) is GenUiParseResult.Ok)

        val deepUnknown129 = """{"version":1,"cardId":"c","extra":${"[".repeat(128)}${"]".repeat(128)},"root":{"type":"divider","id":"d"}}"""
        assertEquals("max_depth_exceeded", (parseGenUiCard(deepUnknown129) as GenUiParseResult.Failure).code)

        val json129 = "[".repeat(129) + "]".repeat(129)
        try {
            parseStrictGenUiJson(json129)
            fail("Expected JSON depth 129 to be rejected")
        } catch (e: GenUiValidationException) {
            assertEquals("max_depth_exceeded", e.code)
        }
        val cardDepth129 = parseGenUiCard(json129)
        assertEquals("max_depth_exceeded", (cardDepth129 as GenUiParseResult.Failure).code)
    }

    @Test
    fun enforcesNodeCountAt256AndRejects257() {
        fun cardWithNodes(totalNodes: Int): String {
            // 1 root stack + (totalNodes - 1) divider children
            val children = (1 until totalNodes).joinToString(",") { """{"type":"divider","id":"d$it"}""" }
            return """{"version":1,"cardId":"nodes-$totalNodes","root":{"type":"stack","id":"root","children":[$children]}}"""
        }

        val ok256 = parseGenUiCard(cardWithNodes(256))
        assertTrue("Expected 256 nodes to pass, got $ok256", ok256 is GenUiParseResult.Ok)

        val fail257 = parseGenUiCard(cardWithNodes(257))
        assertEquals("max_nodes_exceeded", (fail257 as GenUiParseResult.Failure).code)
    }

    @Test
    fun validatesRelativePathsExhaustively() {
        val accepted = listOf(
            "src/main.kt" to "src/main.kt",
            "docs/~draft.md" to "docs/~draft.md",
            "a/b/c.txt" to "a/b/c.txt",
            "src\\main.kt" to "src/main.kt",
            // Contract at goat2 6c9e189b4f (#6768): a leading URI scheme is refused (see rejectedUnsafe), a colon
            // later in the path is not.
            "src/main.rs:12" to "src/main.rs:12",
            "a".repeat(512) to "a".repeat(512),
            // 170 Korean chars = 510 UTF-8 bytes + 2 ASCII = 512 UTF-8 bytes
            ("가".repeat(170) + "ab") to ("가".repeat(170) + "ab"),
        )
        for ((input, expected) in accepted) {
            assertEquals("Expected accept for $input", expected, validateGenUiRelativePath(input))
        }

        val rejectedUnsafe = listOf(
            "src:main.rs",
            "mailto:x",
            "http:foo/bar",
            "custom+scheme-1.0:foo",
            "\u212Aey:x",
            "~",
            "~/x",
            "~user/file.txt",
            "https://example.com/a",
            "file:etc/passwd",
            "FILE:etc/passwd",
            "file:///etc/passwd",
            "../",
            "../secret",
            "./",
            "./file.txt",
            "a/../b",
            "a/./b",
            ".",
            "..",
            "a/.",
            "a/..",
            "C:",
            "C:/Windows/win.ini",
            "c:\\Windows\\win.ini",
            "Z:file.txt",
            "\\etc\\passwd",
            "..\\etc\\passwd",
            "a\\..\\b",
            "a\\\\b",
            "/etc/passwd",
            "//server/share",
            "a//b",
            "a/",
            "a/%2e%2e/b",
            "a/%2E%2E/b",
            "a%2fb",
            "a%2Fb",
            "a%5cb",
            "a%5Cb",
        )
        for (path in rejectedUnsafe) {
            try {
                validateGenUiRelativePath(path)
                fail("Expected unsafe_path for <$path>")
            } catch (e: GenUiValidationException) {
                assertEquals("Wrong code for <$path>", "unsafe_path", e.code)
            }
        }

        val rejectedInvalid = listOf(
            "",
            "a".repeat(513),
            // 171 Korean chars = 513 UTF-8 bytes (> 512 bytes in Rust even though 171 UTF-16 chars)
            "가".repeat(171),
            "a\u0000b",
            "a\u0001b",
            "a\tb",
            "a\nb",
            "a\rb",
            "a\u001fb",
            "a\u007fb",
        )
        for (path in rejectedInvalid) {
            try {
                validateGenUiRelativePath(path)
                fail("Expected invalid_path for <$path>")
            } catch (e: GenUiValidationException) {
                assertEquals("Wrong code for <$path>", "invalid_path", e.code)
            }
        }
    }

    @Test
    fun rejectsIdentifiersThatRepeatInOneList() {
        fun code(root: String) = (parseGenUiCard("""{"version":1,"cardId":"c","root":$root}""") as? GenUiParseResult.Failure)?.code
        fun line(id: String) = """{"type":"divider","id":"$id"}"""
        fun stack(id: String, vararg children: String) = """{"type":"stack","id":"$id","children":[${children.joinToString()}]}"""
        fun tab(id: String, vararg children: String) = """{"id":"$id","label":"L","children":[${children.joinToString()}]}"""
        fun tabs(vararg tabs: String) = """{"type":"tabs","id":"n","tabs":[${tabs.joinToString()}]}"""
        fun table(vararg keys: String) = """{"type":"table","id":"n","columns":[${keys.joinToString { """{"key":"$it","label":"L"}""" }}],"rows":[]}"""
        fun choice(type: String, vararg values: String) =
            """{"type":"$type","id":"n","label":"L","stateKey":"s","options":[${values.joinToString { """{"value":"$it","label":"L"}""" }}]}"""
        val expected = listOf(
            stack("r", line("a"), line("a")) to "duplicate_node_id",
            tabs(tab("x", line("a"), line("a"))) to "duplicate_node_id",
            stack("r", stack("p", line("a")), stack("q", line("a"))) to null,
            tabs(tab("x"), tab("x")) to "duplicate_tab_id",
            tabs(tab("x", line("a")), tab("X", line("a"))) to null,
            table("k", "k") to "duplicate_column_key",
            choice("select", "v", "v") to "duplicate_option_value",
            choice("radio_group", "v", "v") to "duplicate_option_value",
            choice("select", "v", "V", " v") to null,
        )
        assertEquals(expected.map { it.second }, expected.map { code(it.first) })
    }
}
