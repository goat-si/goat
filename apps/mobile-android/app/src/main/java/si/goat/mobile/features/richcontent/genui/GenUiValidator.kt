package si.goat.mobile.features.richcontent.genui

import java.util.Locale

/**
 * Pure Zone-A parser and zero-egress validator for the Declarative GenUI Interactive Card Protocol v1.
 *
 * Mirrors:
 * - RN: `packages/goat2-client/src/genui/validate.ts`
 * - Rust: `crates/goat2-contracts/src/genui/validate.rs`
 *
 * ## RN vs Rust differences (trust-boundary resolution: reject what EITHER rejects)
 * 1. **Duplicate JSON object keys**:
 *    - RN (`validate.ts:659`): `JSON.parse` keeps the last duplicate key.
 *    - Rust (`mod.rs` serde structs): rejects duplicate struct fields.
 *    - Resolution: [parseStrictGenUiJson] rejects duplicate object keys everywhere (`duplicate_key`).
 * 2. **Forbidden prototype-pollution keys on arbitrary JSON objects**:
 *    - RN (`validate.ts:120`): checks `FORBIDDEN_KEYS` on identifiers and `initialState`/`intents` map keys;
 *      unknown extra keys on root/node objects are ignored.
 *    - Rust (`validate.rs:70`): checks `FORBIDDEN_STATE_KEYS` on identifiers and `BTreeMap` keys; serde
 *      ignores unknown struct fields.
 *    - Resolution: [parseStrictGenUiJson] rejects `FORBIDDEN_KEYS` (case-insensitive) on EVERY JSON
 *      object key at root or nested depth (`forbidden_key`), and [assertIdentifier] enforces it on values.
 * 3. **`validateGenUiRelativePath` length unit**:
 *    - RN (`validate.ts:168`): `raw.length > 512` (UTF-16 code units).
 *    - Rust (`validate.rs:145`): `path.len() > 512` (UTF-8 bytes).
 *    - Resolution: reject if `raw.isEmpty() || raw.length > 512 || raw.encodeToByteArray().size > 512`.
 * 4. **`validateGenUiRelativePath` URI scheme blocking**:
 *    - RN (`validate.ts:181`): blocks all RFC 3986 URI schemes `/^[a-z][a-z0-9+.-]*:/`.
 *    - Rust (`validate.rs:161,179`): blocks only `file:` and single-letter drives `^[A-Za-z]:`.
 *    - Resolution: block all `/^[a-z][a-z0-9+.-]*:/` schemes (superset of `file:` and drives).
 * 5. **`hasProtocolRelativeUrl` boundary and host matching**:
 *    - RN (`validate.ts:130`): requires `(?:[:/]|$)` after the host (misses `//evil.example ` with trailing
 *      space) but matches any Unicode `\s` boundary before `//`.
 *    - Rust (`validate.rs:79-110`): matches `//evil.example` before any delimiter (including space/`)`),
 *      but only checks ASCII whitespace before `//`.
 *    - Resolution: reject when EITHER the RN regex OR the Rust host scanner matches.
 * 6. **Integer fields (`version`, `grid.columns`, `heading.level`, `open_file.line`)**:
 *    - RN (`validate.ts:252,380,426,671`): JS `Number.isInteger(1.0)` accepts float syntax `1.0`.
 *    - Rust (`mod.rs:57,225,271,519` + `serde_json`): `u32`/`u8` rejects float syntax `1.0`.
 *    - Resolution: require exact integer JSON syntax (`exactInt != null`) for integer fields.
 * 7. **String length unit (`MAX_STRING_CHARS = 4_096`)**:
 *    - RN (`validate.ts:135`): `value.length > 4_096` (UTF-16 code units; tighter for astral chars).
 *    - Rust (`validate.rs:113`): `value.chars().count() > 4_096` (Unicode scalar values).
 *    - Resolution: enforce `value.length > MAX_STRING_CHARS` (UTF-16 code units, strictly tighter).
 * 8. **Lone UTF-16 surrogates & non-finite JSON numbers**:
 *    - RN (`validate.ts:659`): JS `JSON.parse` allows lone surrogates (`\uD800`) and turns `1e999` into `Infinity`.
 *    - Rust (`serde_json`): rejects lone surrogates and out-of-range numbers during parsing.
 *    - Resolution: [parseStrictGenUiJson] rejects both lone surrogates (`invalid_json`) and non-finite numbers (`invalid_number`).
 * 9. **Card UTF-8 byte ceiling (`MAX_CARD_BYTES = 65_536`)**:
 *    - RN (`validate.ts:650`): enforces 65,536 UTF-8 bytes in `parseGenUiCard`.
 *    - Rust (`mod.rs:19`, `validate.rs:573`): declares `MAX_GENUI_CARD_BYTES = 65_536` but `validate_genui_card` validates a struct.
 *    - Resolution: enforce 65,536 UTF-8 bytes upfront in [parseGenUiCard] and [parseStrictGenUiJson].
 * 10. **Optional collection `null` fields & `submit_form.fields` error code**:
 *    - RN (`validate.ts:680,692,705`, `genui.test.ts:245-271`): explicitly accepts `null` for `initialState`,
 *      `bindings`, and `intents`; uses `invalid_intent` for `submit_form.fields > 128` (Rust `validate.rs:615`
 *      uses `collection_too_large`).
 *    - Rust (`mod.rs:64-69`): `initial_state`, `bindings` and `intents` are non-optional BTreeMap/Vec with
 *      `#[serde(default)]`, so absent is empty and an explicit `null` fails to deserialize.
 *    - Resolution: absent is empty, explicit `null` is rejected for those three (stricter than RN's test, which
 *      accepts it); `null` stays accepted for the `Option` fields (title, subtitle, dismissible, node props).
 *      Error code for `submit_form.fields > 128` follows RN (`invalid_intent`).
 * 11. **ECMAScript whitespace before a protocol-relative URL**:
 *    - RN (`validate.ts:130`): JS `\s` includes U+00A0, U+1680, U+2000-U+200A, U+2028, U+2029, U+202F, U+205F,
 *      U+3000 and U+FEFF. java.util.regex `\s` is ASCII only and Kotlin `isWhitespace` misses U+FEFF.
 *    - Resolution: [ECMASCRIPT_WHITESPACE_CLASS] and [isEcmaScriptWhitespace] spell the set out.
 */

internal val FORBIDDEN_KEYS: Set<String> = setOf(
    "__proto__",
    "constructor",
    "prototype",
    "tostring",
    "valueof",
    "hasownproperty",
)

internal val EGRESS_AND_SCRIPT_MARKERS: List<String> = listOf(
    "http://",
    "https://",
    "javascript:",
    "vbscript:",
    "data:",
    "blob:",
    "file:",
    "about:",
    "url(",
    "@import",
    "<script",
    "<iframe",
    "<object",
    "<embed",
)

/**
 * ECMAScript `\s` (WhiteSpace and LineTerminator, ECMA-262 22.2.2.9), which RN's regex at validate.ts:130
 * uses. java.util.regex `\s` is ASCII only and misses U+00A0, U+1680, U+2000-U+200A, U+2028, U+2029,
 * U+202F, U+205F, U+3000 and U+FEFF, so the class is spelled out.
 */
private const val ECMASCRIPT_WHITESPACE_CLASS =
    "\\t\\n\\u000B\\f\\r \\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000\\uFEFF"

private fun isEcmaScriptWhitespace(c: Char): Boolean = when (c) {
    '\t', '\n', '\u000B', '\u000C', '\r', ' ', '\u00A0', '\u1680', '\u2028', '\u2029', '\u202F', '\u205F',
    '\u3000', '\uFEFF',
    -> true
    else -> c in '\u2000'..'\u200A' || c.isWhitespace()
}

private val RN_PROTOCOL_RELATIVE_REGEX = Regex(
    "(?:^|[" + ECMASCRIPT_WHITESPACE_CLASS + "(\"'=])//" +
        """(?:localhost(?:[:/]|$)|\[::1\](?:[:/]|$)|[a-z0-9-]+(?:\.[a-z0-9-]+)+(?:[:/]|$))""",
)

private val URI_SCHEME_REGEX = Regex("""^[a-z][a-z0-9+.-]*:""")
private val DRIVE_LETTER_REGEX = Regex("""^[A-Za-z]:""")

/** Returns true if [value] is a safe GenUI ASCII identifier (`1..=64` of `[A-Za-z0-9_.-]`, non-forbidden). */
fun isValidGenUiIdentifier(value: String): Boolean {
    if (value.isEmpty() || value.length > MAX_IDENTIFIER_CHARS) return false
    for (i in 0 until value.length) {
        val c = value[i].code
        val ok = (c in 48..57) ||
            (c in 65..90) ||
            (c in 97..122) ||
            c == 95 || // _
            c == 45 || // -
            c == 46    // .
        if (!ok) return false
    }
    return !FORBIDDEN_KEYS.contains(value.lowercase(Locale.ROOT))
}

internal fun failValidation(code: String, message: String): Nothing {
    throw GenUiValidationException(code, message)
}

internal fun assertIdentifier(field: String, raw: GenUiJsonValue?): String {
    val str = (raw as? GenUiJsonValue.Str)?.value
        ?: failValidation("invalid_identifier", "$field must be 1..=$MAX_IDENTIFIER_CHARS ASCII characters")
    if (str.isEmpty() || str.length > MAX_IDENTIFIER_CHARS) {
        failValidation("invalid_identifier", "$field must be 1..=$MAX_IDENTIFIER_CHARS ASCII characters")
    }
    if (FORBIDDEN_KEYS.contains(str.lowercase(Locale.ROOT))) {
        failValidation("forbidden_key", "$field uses a forbidden key")
    }
    if (!isValidGenUiIdentifier(str)) {
        failValidation("invalid_identifier", "$field contains disallowed characters")
    }
    return str
}

internal fun assertIdentifierString(field: String, value: String): String {
    if (value.isEmpty() || value.length > MAX_IDENTIFIER_CHARS) {
        failValidation("invalid_identifier", "$field must be 1..=$MAX_IDENTIFIER_CHARS ASCII characters")
    }
    if (FORBIDDEN_KEYS.contains(value.lowercase(Locale.ROOT))) {
        failValidation("forbidden_key", "$field uses a forbidden key")
    }
    if (!isValidGenUiIdentifier(value)) {
        failValidation("invalid_identifier", "$field contains disallowed characters")
    }
    return value
}

/**
 * Union of RN's regex (`validate.ts:130`) and Rust's scanner (`validate.rs:79-110`):
 * blocks protocol-relative URLs while preserving `// code comments`.
 */
private fun hasProtocolRelativeUrl(lower: String): Boolean {
    if (RN_PROTOCOL_RELATIVE_REGEX.containsMatchIn(lower)) return true
    val len = lower.length
    var i = 0
    while (i + 2 < len) {
        if (lower[i] == '/' && lower[i + 1] == '/') {
            val boundary = i == 0 || when (lower[i - 1]) {
                ' ', '\t', '\n', '\r', '(', '"', '\'', '=' -> true
                else -> isEcmaScriptWhitespace(lower[i - 1])
            }
            if (boundary) {
                var end = i + 2
                while (end < len) {
                    val ch = lower[end]
                    val hostChar = (ch in 'a'..'z') || (ch in '0'..'9') ||
                        ch == '.' || ch == '-' || ch == '[' || ch == ']' || ch == ':'
                    if (!hostChar) break
                    end += 1
                }
                if (end > i + 2) {
                    val host = lower.substring(i + 2, end)
                    if (host.contains('.') ||
                        host == "localhost" ||
                        host.startsWith("localhost:") ||
                        host.startsWith("[::1]")
                    ) {
                        return true
                    }
                }
            }
        }
        i += 1
    }
    return false
}

internal fun assertSafeText(field: String, raw: GenUiJsonValue?): String {
    val value = (raw as? GenUiJsonValue.Str)?.value
        ?: failValidation("invalid_string", "$field must be a string")
    if (value.length > MAX_STRING_CHARS) {
        failValidation("string_too_long", "$field exceeds $MAX_STRING_CHARS chars")
    }
    if (value.indexOf('\u0000') >= 0) {
        failValidation("invalid_control_char", "$field contains NUL byte")
    }
    val lower = value.lowercase(Locale.ROOT)
    for (marker in EGRESS_AND_SCRIPT_MARKERS) {
        if (lower.contains(marker)) {
            failValidation("egress_or_script_blocked", "$field contains disallowed token $marker")
        }
    }
    if (hasProtocolRelativeUrl(lower)) {
        failValidation("egress_or_script_blocked", "$field contains protocol-relative URL marker")
    }
    return value
}

internal fun optionalSafeText(field: String, raw: GenUiJsonValue?): String? {
    if (raw == null || raw is GenUiJsonValue.Null) return null
    return assertSafeText(field, raw)
}

internal fun optionalBool(field: String, raw: GenUiJsonValue?): Boolean? {
    if (raw == null || raw is GenUiJsonValue.Null) return null
    val boolVal = (raw as? GenUiJsonValue.Bool)?.value
        ?: failValidation("invalid_boolean", "$field must be boolean")
    return boolVal
}

internal fun <T> optionalEnum(field: String, raw: GenUiJsonValue?, parser: (String) -> T?): T? {
    if (raw == null || raw is GenUiJsonValue.Null) return null
    val str = (raw as? GenUiJsonValue.Str)?.value
        ?: failValidation("invalid_enum", "$field has invalid value")
    return parser(str) ?: failValidation("invalid_enum", "$field has invalid value")
}

/**
 * Validates that a workspace-relative path for `open_file` has no traversal, home prefix,
 * URI scheme, drive letter, percent-encoded separator, or control character.
 * Returns the slash-normalized relative path (matching RN `validate.ts:167-202` and Rust `validate.rs:144-194`).
 */
fun validateGenUiRelativePath(raw: String): String {
    if (raw.isEmpty() || raw.length > MAX_RELATIVE_PATH_CHARS || raw.encodeToByteArray().size > MAX_RELATIVE_PATH_CHARS) {
        failValidation("invalid_path", "relativePath must be 1..=$MAX_RELATIVE_PATH_CHARS characters/bytes")
    }
    for (i in 0 until raw.length) {
        val code = raw[i].code
        if (code < 0x20 || code == 0x7f) {
            failValidation("invalid_path", "relativePath contains control characters")
        }
    }
    val normalized = raw.replace('\\', '/')
    val lower = normalized.lowercase(Locale.ROOT)
    if (normalized.startsWith("/") ||
        normalized.startsWith("//") ||
        lower.startsWith("file:") ||
        URI_SCHEME_REGEX.containsMatchIn(lower) ||
        lower.contains("%2e") ||
        lower.contains("%2f") ||
        lower.contains("%5c")
    ) {
        failValidation("unsafe_path", "relativePath must be workspace-relative")
    }
    if (normalized.startsWith("~")) {
        failValidation("unsafe_path", "relativePath cannot start with ~")
    }
    if (normalized.length >= 2 && DRIVE_LETTER_REGEX.containsMatchIn(normalized)) {
        failValidation("unsafe_path", "relativePath cannot specify a drive letter")
    }
    for (segment in normalized.split('/')) {
        if (segment.isEmpty() || segment == "." || segment == "..") {
            failValidation("unsafe_path", "relativePath cannot contain empty, `.`, or `..` segments")
        }
    }
    return normalized
}

internal fun parseStateValue(field: String, raw: GenUiJsonValue?): GenUiStateValue = when (raw) {
    is GenUiJsonValue.Null -> GenUiStateValue.Null
    is GenUiJsonValue.Bool -> GenUiStateValue.Bool(raw.value)
    is GenUiJsonValue.Num -> {
        if (!raw.value.isFinite()) failValidation("invalid_number", "$field must be finite")
        GenUiStateValue.Number(raw.value)
    }
    is GenUiJsonValue.Str -> GenUiStateValue.Str(assertSafeText(field, raw))
    is GenUiJsonValue.Arr -> {
        if (raw.items.size > MAX_COLLECTION_ITEMS) {
            failValidation("collection_too_large", "$field exceeds limit")
        }
        GenUiStateValue.StringList(
            raw.items.mapIndexed { idx, entry -> assertSafeText("$field[$idx]", entry) },
        )
    }
    else -> failValidation("invalid_state_value", "$field must be null, boolean, number, string, or string[]")
}

private fun parseIntent(raw: GenUiJsonValue?): GenUiIntent {
    val obj = (raw as? GenUiJsonValue.Obj)?.entries
        ?: failValidation("invalid_intent", "intent must be an object")
    val kind = (obj["kind"] as? GenUiJsonValue.Str)?.value
    return when (kind) {
        "send_prompt" -> GenUiIntent.SendPrompt(
            promptTemplate = assertSafeText("send_prompt.promptTemplate", obj["promptTemplate"]),
        )
        "submit_form" -> {
            val fieldsArr = (obj["fields"] as? GenUiJsonValue.Arr)?.items
            if (fieldsArr == null || fieldsArr.size > MAX_STATE_ENTRIES) {
                failValidation("invalid_intent", "submit_form.fields must be an array within bounds")
            }
            GenUiIntent.SubmitForm(
                title = optionalSafeText("submit_form.title", obj["title"]),
                fields = fieldsArr.mapIndexed { idx, entry -> assertIdentifier("submit_form.fields[$idx]", entry) },
            )
        }
        "set_state" -> GenUiIntent.SetState(
            stateKey = assertIdentifier("set_state.stateKey", obj["stateKey"]),
            value = parseStateValue("set_state.value", obj["value"]),
        )
        "reset_state" -> GenUiIntent.ResetState
        "copy_text" -> GenUiIntent.CopyText(
            textTemplate = assertSafeText("copy_text.textTemplate", obj["textTemplate"]),
        )
        "open_file" -> {
            val rawPath = (obj["relativePath"] as? GenUiJsonValue.Str)?.value
                ?: failValidation("invalid_path", "relativePath must be 1..=$MAX_RELATIVE_PATH_CHARS characters/bytes")
            val relativePath = validateGenUiRelativePath(rawPath)
            val lineRaw = obj["line"]
            val line: Int? = if (lineRaw == null || lineRaw is GenUiJsonValue.Null) {
                null
            } else {
                val exact = (lineRaw as? GenUiJsonValue.Num)?.exactInt
                if (exact == null || exact < 1L || exact > MAX_OPEN_FILE_LINE.toLong()) {
                    failValidation("invalid_line", "open_file.line must be a positive integer")
                }
                exact.toInt()
            }
            GenUiIntent.OpenFile(relativePath = relativePath, line = line)
        }
        "run_command_proposal" -> GenUiIntent.RunCommandProposal(
            commandTemplate = assertSafeText("run_command_proposal.commandTemplate", obj["commandTemplate"]),
            rationale = optionalSafeText("run_command_proposal.rationale", obj["rationale"]),
        )
        "dismiss" -> GenUiIntent.Dismiss
        else -> failValidation("unknown_intent_kind", "unsupported intent kind: $kind")
    }
}

private fun parseBinding(raw: GenUiJsonValue?): GenUiStateBinding {
    val obj = (raw as? GenUiJsonValue.Obj)?.entries
        ?: failValidation("invalid_binding", "binding must be an object")
    val kind = (obj["kind"] as? GenUiJsonValue.Str)?.value
    return when (kind) {
        "value" -> {
            val defaultRaw = obj["defaultValue"]
            val defaultValue = if (defaultRaw == null || defaultRaw is GenUiJsonValue.Null) {
                null
            } else {
                parseStateValue("binding.defaultValue", defaultRaw)
            }
            GenUiStateBinding.Value(
                nodeId = assertIdentifier("binding.nodeId", obj["nodeId"]),
                stateKey = assertIdentifier("binding.stateKey", obj["stateKey"]),
                defaultValue = defaultValue,
            )
        }
        "visibility", "disabled" -> {
            val op = optionalEnum("binding.op", obj["op"], GenUiConditionOp::fromWire)
                ?: failValidation("invalid_binding", "condition binding requires op")
            val compareRaw = obj["compareTo"]
            val compareTo = if (compareRaw == null || compareRaw is GenUiJsonValue.Null) {
                null
            } else {
                parseStateValue("binding.compareTo", compareRaw)
            }
            val nodeId = assertIdentifier("binding.nodeId", obj["nodeId"])
            val stateKey = assertIdentifier("binding.stateKey", obj["stateKey"])
            if (kind == "visibility") {
                GenUiStateBinding.Visibility(nodeId = nodeId, stateKey = stateKey, op = op, compareTo = compareTo)
            } else {
                GenUiStateBinding.Disabled(nodeId = nodeId, stateKey = stateKey, op = op, compareTo = compareTo)
            }
        }
        "text_template" -> GenUiStateBinding.TextTemplate(
            nodeId = assertIdentifier("binding.nodeId", obj["nodeId"]),
            template = assertSafeText("binding.template", obj["template"]),
        )
        "computed" -> {
            val op = optionalEnum("binding.op", obj["op"], GenUiComputedOp::fromWire)
                ?: failValidation("invalid_binding", "computed binding requires op")
            val srcArr = (obj["sourceKeys"] as? GenUiJsonValue.Arr)?.items
            if (srcArr == null || srcArr.isEmpty() || srcArr.size > MAX_COMPUTED_SOURCES) {
                failValidation("invalid_computed_sources", "computed.sourceKeys must contain 1..=$MAX_COMPUTED_SOURCES keys")
            }
            GenUiStateBinding.Computed(
                targetKey = assertIdentifier("binding.targetKey", obj["targetKey"]),
                op = op,
                sourceKeys = srcArr.mapIndexed { idx, entry -> assertIdentifier("binding.sourceKeys[$idx]", entry) },
                separator = optionalSafeText("binding.separator", obj["separator"]),
            )
        }
        else -> failValidation("unknown_binding_kind", "unsupported binding kind: $kind")
    }
}

/**
 * Parses and strictly validates a declarative GenUI interactive card JSON payload (zero-egress, CSP-safe).
 * Mirrors RN `parseGenUiCard(raw, { streaming })` (`packages/goat2-client/src/genui/validate.ts:649-736`).
 */
fun parseGenUiCard(code: String, streaming: Boolean = false): GenUiParseResult {
    return try {
        val parsed = parseStrictGenUiJson(code)
        val obj = (parsed as? GenUiJsonValue.Obj)?.entries
            ?: failValidation("invalid_root", "card must be a JSON object")

        val versionNum = obj["version"] as? GenUiJsonValue.Num
        if (versionNum?.exactInt != GENUI_PROTOCOL_VERSION.toLong()) {
            failValidation("unsupported_version", "expected version $GENUI_PROTOCOL_VERSION")
        }

        val cardId = assertIdentifier("cardId", obj["cardId"])
        val title = optionalSafeText("title", obj["title"])
        val subtitle = optionalSafeText("subtitle", obj["subtitle"])
        val dismissible = optionalBool("dismissible", obj["dismissible"])

        val initialState = LinkedHashMap<String, GenUiStateValue>()
        val rawState = obj["initialState"]
        // Absent is empty; an explicit null is rejected (Rust mod.rs GenUiCardSpec: non-optional
        // BTreeMap/Vec with #[serde(default)] fail on null). RN validate.ts:680/692/705 accepts null.
        if (rawState != null) {
            val stateObj = (rawState as? GenUiJsonValue.Obj)?.entries
                ?: failValidation("invalid_state", "initialState must be an object")
            if (stateObj.size > MAX_STATE_ENTRIES) {
                failValidation("too_many_state_entries", "initialState exceeds limit")
            }
            for ((k, v) in stateObj) {
                val safeKey = assertIdentifierString("initialState.key", k)
                initialState[safeKey] = parseStateValue("initialState.$safeKey", v)
            }
        }

        val intents = LinkedHashMap<String, GenUiIntent>()
        val rawIntents = obj["intents"]
        if (rawIntents != null) {
            val intentsObj = (rawIntents as? GenUiJsonValue.Obj)?.entries
                ?: failValidation("invalid_intents", "intents must be an object")
            if (intentsObj.size > MAX_INTENTS) {
                failValidation("too_many_intents", "intents exceeds limit")
            }
            for ((k, v) in intentsObj) {
                val safeId = assertIdentifierString("intent.id", k)
                intents[safeId] = parseIntent(v)
            }
        }

        val bindings = ArrayList<GenUiStateBinding>()
        val rawBindings = obj["bindings"]
        if (rawBindings != null) {
            val bindingItems = (rawBindings as? GenUiJsonValue.Arr)?.items
            if (bindingItems == null || bindingItems.size > MAX_BINDINGS) {
                failValidation("too_many_bindings", "bindings must be an array within bounds")
            }
            for (b in bindingItems) bindings.add(parseBinding(b))
        }

        val counter = NodeCounter()
        val root = parseGenUiNode(obj["root"], depth = 1, counter = counter, intents = intents)

        GenUiParseResult.Ok(
            GenUiCardSpec(
                version = GENUI_PROTOCOL_VERSION,
                cardId = cardId,
                title = title,
                subtitle = subtitle,
                root = root,
                initialState = initialState,
                bindings = bindings,
                intents = intents,
                dismissible = dismissible,
            ),
        )
    } catch (e: GenUiValidationException) {
        GenUiParseResult.Failure(
            code = e.code,
            message = e.message,
            incomplete = streaming && e.syntaxIncompleteEligible,
        )
    }
}
