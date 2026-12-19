package si.goat.mobile.features.richcontent.genui

import si.goat.mobile.features.richcontent.livehtml.utf8ByteCountUpTo

/**
 * Pure Zone-A parser and zero-egress validator for the Declarative GenUI Interactive Card Protocol v1.
 *
 * Canonical reference: Rust contract (`crates/goat2-contracts/src/genui/mod.rs`, `validate.rs`, and
 * `serde_json` deserialization). Mirrors RN (`packages/goat2-client/src/genui/validate.ts`) where
 * RN matches the contract.
 *
 * ## Where RN differs, Kotlin follows the Rust contract
 * 1. **ASCII-only lowercasing & protocol-relative URL scan (N16-201, N16-206, goat2 #6768)**:
 *    - Contract (goat2 6c9e189b4f, `validate.rs:69,79-133,148,157`): lowercases ASCII only
 *      (`to_ascii_lowercase`) and scans Unicode scalars. A `//` counts at the start of the text or
 *      after a boundary: any of the 25 Unicode White_Space scalars (`char::is_whitespace`), U+FEFF,
 *      or `( " ' =`. The ASCII host token (`[a-z0-9.\[\]:-]`) is refused when it contains `.`, is
 *      `localhost`, or starts with `localhost:` or `[::1]` (so `"See //evil.example for details"`,
 *      `"//localhost\u0130"` and `"//localhost\u212A"` are refused). The wider token that also takes
 *      non-ASCII scalars up to White_Space is refused when it has a non-ASCII scalar and a dot
 *      (`.`, U+3002, U+FF0E or U+FF61). There is no IDNA mapping.
 *    - The shared vectors in `text_vectors.json` (SHA-256 pinned in `GenUiContractTextVectorsTest`)
 *      fix this behaviour for Kotlin, Rust and TypeScript alike.
 * 2. **Explicit `null` for `initialState`, `bindings`, `intents` (N16-203)**:
 *    - Contract (`mod.rs:64-69`): non-`Option` `BTreeMap`/`Vec` with `#[serde(default)]`, so absent
 *      is empty and explicit `null` is rejected.
 *    - RN (`validate.ts:680,692,705`): accepts explicit `null` as empty.
 * 3. **JSON reader (`serde_json`) semantics (N16-204)**:
 *    - Unknown struct fields are ignored completely (forbidden keys, duplicate keys, escaped
 *      `\u0000`, lone UTF-16 surrogates, and out-of-range numbers like `1e999` inside unknown fields
 *      are ignored).
 *    - Duplicate known struct fields fail (`duplicate_key`), matching `serde` duplicate-field errors;
 *      duplicate keys in `initialState` and `intents` maps keep the last entry (`BTreeMap`).
 *      (RN `JSON.parse` keeps the last key everywhere.)
 *    - Forbidden prototype-pollution keys are checked only on identifiers and `initialState`/`intents`
 *      map keys (`validate.rs:70`), not globally on unknown object keys.
 *    - Lone UTF-16 surrogates (escaped or raw) fail (`invalid_json`) when a string or map key is read
 *      (`serde_json` lone surrogate); ignored in unknown fields. (RN `JSON.parse` accepts them.)
 *    - Out-of-range numbers (`1e999`) are kept lexically and fail (`invalid_number`) when read in a
 *      numeric field (`serde_json` number out of range); ignored in unknown fields. (RN yields `Infinity`.)
 *    - Nesting depth cap is [MAX_JSON_DEPTH] = 128 (`serde_json`'s recursion limit; iterative reader).
 *    - Raw NUL (`\u0000`) is invalid JSON (`invalid_json`); escaped `\u0000` is legal JSON and
 *      rejected on read by text (`invalid_control_char`), identifier (`invalid_identifier`), enum
 *      (`invalid_enum`), and path (`invalid_path`) validators.
 *    - Leading BOM (`\uFEFF`) and any non-JSON whitespace around the document are rejected
 *      (`invalid_json`, matching `serde_json::from_str`; RN's `raw.trim()` strips ECMAScript
 *      whitespace including BOM and NBSP). Only RFC 8259 whitespace (` `, `\t`, `\r`, `\n`) is skipped.
 * 4. **Integer field syntax (N16-205)**:
 *    - Contract (`mod.rs:57,225,271,519` + `serde_json`): `version`, `grid.columns`, `heading.level`,
 *      and `open_file.line` are `u32`/`u8` and reject float syntax (`1.0`, `2e0`).
 *    - RN (`validate.ts:252,380,426,671`): JS `Number.isInteger` accepts `1.0` and `2e0`.
 * 5. **`validateGenUiRelativePath` rules (N16-206)**:
 *    - Contract (goat2 6c9e189b4f, `validate.rs:166-241`): 1..=512 UTF-8 bytes (RN counts UTF-16
 *      units), control bytes `< 0x20` or `0x7f`, `\` -> `/`, leading `/` or `//`, `file:` (ASCII
 *      lowercase), any leading URI scheme `[a-z][a-z0-9+.-]*:` with U+212A counted as `k` (so
 *      `"src:main.rs"` and `"mailto:x"` are refused, as RN does), `%2e`/`%2f`/`%5c` (ASCII
 *      lowercase), leading `~`, ASCII drive letter `^[A-Za-z]:`, and no empty/`.`/`..` segments.
 * 6. **String length unit (`MAX_STRING_CHARS = 4_096`, N16-206)**:
 *    - Contract (goat2 6c9e189b4f, `validate.rs:136`): counts Unicode scalar values (`value.chars().count()`), ported
 *      with `value.codePointCount(0, value.length)`.
 *    - RN (`validate.ts:135`): counts UTF-16 code units (`value.length`).
 * 7. **`submit_form.fields` > 128 error code (N16-206)**:
 *    - Contract (goat2 6c9e189b4f, `validate.rs:660-663`): returns `"collection_too_large"`.
 *    - RN (`validate.ts:228`): returns `"invalid_intent"`.
 * 8. **Card UTF-8 byte ceiling (`MAX_CARD_BYTES = 65_536`)**:
 *    - Both contract (`mod.rs:19` `MAX_GENUI_CARD_BYTES`) and RN (`validate.ts:650`) agree on 65,536
 *      UTF-8 bytes; enforced upfront before parsing.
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

/** ASCII-only lowercasing (`A`..`Z` -> `a`..`z`), matching Rust `str::to_ascii_lowercase`. */
internal fun asciiLowercase(value: String): String {
    var hasUpper = false
    for (i in 0 until value.length) {
        if (value[i] in 'A'..'Z') {
            hasUpper = true
            break
        }
    }
    if (!hasUpper) return value
    val sb = StringBuilder(value.length)
    for (i in 0 until value.length) {
        val ch = value[i]
        sb.append(if (ch in 'A'..'Z') (ch.code + 32).toChar() else ch)
    }
    return sb.toString()
}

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
    return !FORBIDDEN_KEYS.contains(asciiLowercase(value))
}

internal fun failValidation(code: String, message: String): Nothing {
    throw GenUiValidationException(code, message)
}

internal fun readJsonString(raw: GenUiJsonValue?): String? {
    val str = raw as? GenUiJsonValue.Str ?: return null
    if (str.hasLoneSurrogate) {
        failValidation("invalid_json", "unpaired UTF-16 surrogate in JSON string")
    }
    return str.value
}

internal fun readFiniteDouble(field: String, raw: GenUiJsonValue?): Double? {
    val num = raw as? GenUiJsonValue.Num ?: return null
    return num.value ?: failValidation("invalid_number", "$field number out of finite range: ${num.rawToken}")
}

internal fun readExactInt(field: String, raw: GenUiJsonValue?): Long? {
    val num = raw as? GenUiJsonValue.Num ?: return null
    if (num.value == null) {
        failValidation("invalid_number", "$field number out of finite range: ${num.rawToken}")
    }
    return num.exactInt
}

internal fun assertIdentifier(field: String, raw: GenUiJsonValue?): String {
    val str = readJsonString(raw)
        ?: failValidation("invalid_identifier", "$field must be 1..=$MAX_IDENTIFIER_CHARS ASCII characters")
    return assertIdentifierString(field, str)
}

internal fun assertIdentifierString(field: String, value: String): String {
    if (value.isEmpty() || value.length > MAX_IDENTIFIER_CHARS) {
        failValidation("invalid_identifier", "$field must be 1..=$MAX_IDENTIFIER_CHARS ASCII characters")
    }
    for (i in 0 until value.length) {
        val c = value[i].code
        val ok = (c in 48..57) || (c in 65..90) || (c in 97..122) || c == 95 || c == 45 || c == 46
        if (!ok) {
            failValidation("invalid_identifier", "$field contains disallowed characters")
        }
    }
    if (FORBIDDEN_KEYS.contains(asciiLowercase(value))) {
        failValidation("forbidden_key", "$field uses a forbidden key")
    }
    return value
}

/**
 * Unicode White_Space (Rust char::is_whitespace): the 25 scalars the contract lists in text_vectors.json
 * (goat2 6c9e189b4f, #6768). Java's Character.isWhitespace is a different set, so the list is explicit.
 */
internal val GENUI_WHITE_SPACE_SCALARS: List<Int> =
    listOf(0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x20, 0x85, 0xA0, 0x1680) + (0x2000..0x200A).toList() +
        listOf(0x2028, 0x2029, 0x202F, 0x205F, 0x3000)

private val WHITE_SPACE_SCALAR_SET: Set<Int> = GENUI_WHITE_SPACE_SCALARS.toHashSet()

private fun isWhiteSpaceScalar(cp: Int) = cp in WHITE_SPACE_SCALAR_SET

/** validate.rs is_protocol_relative_boundary: White_Space, U+FEFF and ( " ' =. */
private fun isProtocolRelativeBoundary(cp: Int) =
    isWhiteSpaceScalar(cp) || cp == 0xFEFF || cp == '('.code || cp == '"'.code || cp == '\''.code || cp == '='.code

/** validate.rs is_ascii_host_char. */
private fun isAsciiHostChar(cp: Int) =
    cp in 'a'.code..'z'.code || cp in 'A'.code..'Z'.code || cp in '0'.code..'9'.code ||
        cp == '.'.code || cp == '-'.code || cp == '['.code || cp == ']'.code || cp == ':'.code

/** validate.rs is_host_dot: '.', U+3002, U+FF0E, U+FF61. */
private fun isHostDot(cp: Int) = cp == '.'.code || cp == 0x3002 || cp == 0xFF0E || cp == 0xFF61

/**
 * Port of Rust has_protocol_relative_url (validate.rs, goat2 6c9e189b4f) over Unicode scalars of ASCII-lowercased
 * [lower]: after a boundary //, the ASCII host token is refused when it has a dot or is localhost, starts with
 * localhost: or [::1]; the wider token that also takes non-ASCII scalars (up to White_Space) is refused when it has a
 * non-ASCII scalar and a dot. No IDNA mapping.
 */
private fun hasProtocolRelativeUrl(lower: String): Boolean {
    val cps = lower.codePoints().toArray()
    for (i in cps.indices) {
        if (cps[i] != '/'.code || i + 1 >= cps.size || cps[i + 1] != '/'.code) continue
        if (i > 0 && !isProtocolRelativeBoundary(cps[i - 1])) continue
        val start = i + 2
        var end = start
        while (end < cps.size && isAsciiHostChar(cps[end])) end++
        if (end > start) {
            val host = String(cps, start, end - start)
            if (host.contains('.') || host == "localhost" || host.startsWith("localhost:") || host.startsWith("[::1]")) {
                return true
            }
        }
        var nonAscii = false
        var dot = false
        var k = start
        while (k < cps.size && (isAsciiHostChar(cps[k]) || (cps[k] >= 0x80 && !isWhiteSpaceScalar(cps[k])))) {
            nonAscii = nonAscii || cps[k] >= 0x80
            dot = dot || isHostDot(cps[k])
            k++
        }
        if (nonAscii && dot) return true
    }
    return false
}

/**
 * Port of Rust has_uri_scheme (validate.rs, goat2 6c9e189b4f): [lower] starts with [a-z][a-z0-9+.-]*: where U+212A
 * (Kelvin sign) counts as k.
 */
private fun hasUriScheme(lower: String): Boolean {
    val cps = lower.codePoints().toArray()
    if (cps.isEmpty() || !(cps[0] == 0x212A || cps[0] in 'a'.code..'z'.code || cps[0] in 'A'.code..'Z'.code)) return false
    for (k in 1 until cps.size) {
        val c = cps[k]
        if (c == ':'.code) return true
        val schemeChar = c == 0x212A || c in 'a'.code..'z'.code || c in 'A'.code..'Z'.code || c in '0'.code..'9'.code ||
            c == '+'.code || c == '.'.code || c == '-'.code
        if (!schemeChar) return false
    }
    return false
}

internal fun assertSafeText(field: String, raw: GenUiJsonValue?): String {
    val value = readJsonString(raw)
        ?: failValidation("invalid_string", "$field must be a string")
    if (value.codePointCount(0, value.length) > MAX_STRING_CHARS) {
        failValidation("string_too_long", "$field exceeds $MAX_STRING_CHARS chars")
    }
    if (value.indexOf('\u0000') >= 0) {
        failValidation("invalid_control_char", "$field contains NUL byte")
    }
    val lower = asciiLowercase(value)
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
    val str = readJsonString(raw)
        ?: failValidation("invalid_enum", "$field has invalid value")
    return parser(str) ?: failValidation("invalid_enum", "$field has invalid value")
}

/**
 * Validates that a workspace-relative path for `open_file` has no traversal, home prefix,
 * `file:` prefix, drive letter, percent-encoded separator, or control character.
 * Exact port of Rust `validate_genui_relative_path` (`crates/goat2-contracts/src/genui/validate.rs:189-241`, goat2 6c9e189b4f),
 * returning the slash-normalized relative path.
 */
fun validateGenUiRelativePath(raw: String): String {
    if (raw.isEmpty() || utf8ByteCountUpTo(raw, MAX_RELATIVE_PATH_BYTES) > MAX_RELATIVE_PATH_BYTES) {
        failValidation("invalid_path", "relativePath must be 1..=$MAX_RELATIVE_PATH_BYTES bytes")
    }
    for (i in 0 until raw.length) {
        val code = raw[i].code
        if (code < 0x20 || code == 0x7f) {
            failValidation("invalid_path", "relativePath contains control characters")
        }
    }
    val normalized = raw.replace('\\', '/')
    val lower = asciiLowercase(normalized)
    if (normalized.startsWith("/") ||
        normalized.startsWith("//") ||
        lower.startsWith("file:") ||
        hasUriScheme(lower) ||
        lower.contains("%2e") ||
        lower.contains("%2f") ||
        lower.contains("%5c")
    ) {
        failValidation("unsafe_path", "relativePath must be workspace-relative")
    }
    if (normalized.startsWith("~")) {
        failValidation("unsafe_path", "relativePath cannot start with ~")
    }
    if (normalized.length >= 2 &&
        (normalized[0] in 'A'..'Z' || normalized[0] in 'a'..'z') &&
        normalized[1] == ':'
    ) {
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
        val finite = readFiniteDouble(field, raw)!!
        GenUiStateValue.Number(finite)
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

internal fun parseIntent(raw: GenUiJsonValue?): GenUiIntent {
    val obj = (raw as? GenUiJsonValue.Obj)
        ?: failValidation("invalid_intent", "intent must be an object")
    val kind = readJsonString(obj.field("kind"))
    return when (kind) {
        "send_prompt" -> GenUiIntent.SendPrompt(
            promptTemplate = assertSafeText("send_prompt.promptTemplate", obj.field("promptTemplate")),
        )
        "submit_form" -> {
            val fieldsArr = (obj.field("fields") as? GenUiJsonValue.Arr)?.items
                ?: failValidation("invalid_intent", "submit_form.fields must be an array")
            if (fieldsArr.size > MAX_STATE_ENTRIES) {
                failValidation("collection_too_large", "submit_form.fields exceeds limit")
            }
            GenUiIntent.SubmitForm(
                title = optionalSafeText("submit_form.title", obj.field("title")),
                fields = fieldsArr.mapIndexed { idx, entry -> assertIdentifier("submit_form.fields[$idx]", entry) },
            )
        }
        "set_state" -> GenUiIntent.SetState(
            stateKey = assertIdentifier("set_state.stateKey", obj.field("stateKey")),
            value = parseStateValue("set_state.value", obj.field("value")),
        )
        "reset_state" -> GenUiIntent.ResetState
        "copy_text" -> GenUiIntent.CopyText(
            textTemplate = assertSafeText("copy_text.textTemplate", obj.field("textTemplate")),
        )
        "open_file" -> {
            val rawPath = readJsonString(obj.field("relativePath"))
                ?: failValidation("invalid_path", "relativePath must be 1..=$MAX_RELATIVE_PATH_BYTES bytes")
            val relativePath = validateGenUiRelativePath(rawPath)
            val lineRaw = obj.field("line")
            val line: Int? = if (lineRaw == null || lineRaw is GenUiJsonValue.Null) {
                null
            } else {
                // Contract rule (mod.rs:519): open_file.line is Option<u32>, rejecting float syntax (1.0, 2e0).
                val exact = readExactInt("open_file.line", lineRaw)
                if (exact == null || exact < 1L || exact > MAX_OPEN_FILE_LINE.toLong()) {
                    failValidation("invalid_line", "open_file.line must be a positive integer")
                }
                exact.toInt()
            }
            GenUiIntent.OpenFile(relativePath = relativePath, line = line)
        }
        "run_command_proposal" -> GenUiIntent.RunCommandProposal(
            commandTemplate = assertSafeText("run_command_proposal.commandTemplate", obj.field("commandTemplate")),
            rationale = optionalSafeText("run_command_proposal.rationale", obj.field("rationale")),
        )
        "dismiss" -> GenUiIntent.Dismiss
        else -> failValidation("unknown_intent_kind", "unsupported intent kind: $kind")
    }
}

internal fun parseBinding(raw: GenUiJsonValue?): GenUiStateBinding {
    val obj = (raw as? GenUiJsonValue.Obj)
        ?: failValidation("invalid_binding", "binding must be an object")
    val kind = readJsonString(obj.field("kind"))
    return when (kind) {
        "value" -> {
            val defaultRaw = obj.field("defaultValue")
            val defaultValue = if (defaultRaw == null || defaultRaw is GenUiJsonValue.Null) {
                null
            } else {
                parseStateValue("binding.defaultValue", defaultRaw)
            }
            GenUiStateBinding.Value(
                nodeId = assertIdentifier("binding.nodeId", obj.field("nodeId")),
                stateKey = assertIdentifier("binding.stateKey", obj.field("stateKey")),
                defaultValue = defaultValue,
            )
        }
        "visibility", "disabled" -> {
            val op = optionalEnum("binding.op", obj.field("op"), GenUiConditionOp::fromWire)
                ?: failValidation("invalid_binding", "condition binding requires op")
            val compareRaw = obj.field("compareTo")
            val compareTo = if (compareRaw == null || compareRaw is GenUiJsonValue.Null) {
                null
            } else {
                parseStateValue("binding.compareTo", compareRaw)
            }
            val nodeId = assertIdentifier("binding.nodeId", obj.field("nodeId"))
            val stateKey = assertIdentifier("binding.stateKey", obj.field("stateKey"))
            if (kind == "visibility") {
                GenUiStateBinding.Visibility(nodeId = nodeId, stateKey = stateKey, op = op, compareTo = compareTo)
            } else {
                GenUiStateBinding.Disabled(nodeId = nodeId, stateKey = stateKey, op = op, compareTo = compareTo)
            }
        }
        "text_template" -> GenUiStateBinding.TextTemplate(
            nodeId = assertIdentifier("binding.nodeId", obj.field("nodeId")),
            template = assertSafeText("binding.template", obj.field("template")),
        )
        "computed" -> {
            val op = optionalEnum("binding.op", obj.field("op"), GenUiComputedOp::fromWire)
                ?: failValidation("invalid_binding", "computed binding requires op")
            val srcArr = (obj.field("sourceKeys") as? GenUiJsonValue.Arr)?.items
            if (srcArr == null || srcArr.isEmpty() || srcArr.size > MAX_COMPUTED_SOURCES) {
                failValidation("invalid_computed_sources", "computed.sourceKeys must contain 1..=$MAX_COMPUTED_SOURCES keys")
            }
            GenUiStateBinding.Computed(
                targetKey = assertIdentifier("binding.targetKey", obj.field("targetKey")),
                op = op,
                sourceKeys = srcArr.mapIndexed { idx, entry -> assertIdentifier("binding.sourceKeys[$idx]", entry) },
                separator = optionalSafeText("binding.separator", obj.field("separator")),
            )
        }
        else -> failValidation("unknown_binding_kind", "unsupported binding kind: $kind")
    }
}

/**
 * Parses and strictly validates a declarative GenUI interactive card JSON payload (zero-egress, CSP-safe)
 * against the canonical Rust contract (`crates/goat2-contracts/src/genui/mod.rs`, `validate.rs`).
 */
fun parseGenUiCard(code: String, streaming: Boolean = false): GenUiParseResult {
    return try {
        val parsed = parseStrictGenUiJson(code)
        val obj = (parsed as? GenUiJsonValue.Obj)
            ?: failValidation("invalid_root", "card must be a JSON object")

        // Contract rule (mod.rs:57): version is u32, so float syntax (1.0, 1e0) is rejected.
        val versionExact = readExactInt("version", obj.field("version"))
        if (versionExact != GENUI_PROTOCOL_VERSION.toLong()) {
            failValidation("unsupported_version", "expected version $GENUI_PROTOCOL_VERSION")
        }

        val cardId = assertIdentifier("cardId", obj.field("cardId"))
        val title = optionalSafeText("title", obj.field("title"))
        val subtitle = optionalSafeText("subtitle", obj.field("subtitle"))
        val dismissible = optionalBool("dismissible", obj.field("dismissible"))

        val initialState = LinkedHashMap<String, GenUiStateValue>()
        val rawState = obj.field("initialState")
        // Contract rule (mod.rs:64-69): initialState, bindings, and intents are non-Option
        // BTreeMap/Vec with #[serde(default)], so absent is empty and explicit null is rejected.
        // Duplicate keys inside the two maps keep the last entry (serde BTreeMap behaviour).
        if (rawState != null) {
            val stateObj = (rawState as? GenUiJsonValue.Obj)
                ?: failValidation("invalid_state", "initialState must be an object")
            if (stateObj.entries.size > MAX_STATE_ENTRIES) {
                failValidation("too_many_state_entries", "initialState exceeds limit")
            }
            for ((k, earlier) in stateObj.overwrittenValues) {
                earlier.forEach {
                    checkGenUiSerdeContent("initialState.$k", it)
                    checkGenUiStateValueShape("initialState.$k", it)
                }
            }
            for ((k, v) in stateObj.entries) {
                if (k in stateObj.keysWithLoneSurrogate) {
                    failValidation("invalid_json", "unpaired UTF-16 surrogate in initialState key")
                }
                val safeKey = assertIdentifierString("initialState.key", k)
                checkGenUiSerdeContent("initialState.$safeKey", v)
                initialState[safeKey] = parseStateValue("initialState.$safeKey", v)
            }
        }

        val intents = LinkedHashMap<String, GenUiIntent>()
        val rawIntents = obj.field("intents")
        if (rawIntents != null) {
            val intentsObj = (rawIntents as? GenUiJsonValue.Obj)
                ?: failValidation("invalid_intents", "intents must be an object")
            if (intentsObj.entries.size > MAX_INTENTS) {
                failValidation("too_many_intents", "intents exceeds limit")
            }
            for (earlier in intentsObj.overwrittenValues.values) {
                earlier.forEach {
                    checkGenUiSerdeContent("intent", it)
                    checkGenUiIntentShape(it)
                }
            }
            for ((k, v) in intentsObj.entries) {
                if (k in intentsObj.keysWithLoneSurrogate) {
                    failValidation("invalid_json", "unpaired UTF-16 surrogate in intent key")
                }
                val safeId = assertIdentifierString("intent.id", k)
                checkGenUiSerdeContent("intent.$safeId", v)
                intents[safeId] = parseIntent(v)
            }
        }

        val bindings = ArrayList<GenUiStateBinding>()
        val rawBindings = obj.field("bindings")
        if (rawBindings != null) {
            val bindingItems = (rawBindings as? GenUiJsonValue.Arr)?.items
            if (bindingItems == null || bindingItems.size > MAX_BINDINGS) {
                failValidation("too_many_bindings", "bindings must be an array within bounds")
            }
            for (b in bindingItems) {
                checkGenUiSerdeContent("binding", b)
                bindings.add(parseBinding(b))
            }
        }

        val counter = NodeCounter()
        val rawRoot = obj.field("root")
        checkGenUiSerdeContent("root", rawRoot)
        val root = parseGenUiNode(rawRoot, depth = 1, counter = counter, intents = intents)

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
