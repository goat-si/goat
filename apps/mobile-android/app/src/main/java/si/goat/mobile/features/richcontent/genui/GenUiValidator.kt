package si.goat.mobile.features.richcontent.genui

import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.livehtml.utf8ByteCountUpTo

/**
 * Pure Zone-A parser and zero-egress validator for Declarative GenUI Interactive Card Protocol v1.
 *
 * Delegates to Rust Wave-2 `rich_validate_genui_card_json` (`crates/goat2-client-rich`) when bound,
 * failing closed on Rust rejections. When unbound in JVM tests, enforces exact parity with the
 * Rust contract (`crates/goat2-contracts/src/genui/{mod,validate}.rs`, pinned `text_vectors.json`).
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

internal fun asciiLowercase(value: String): String {
    var hasUpper = false
    for (i in value.indices) {
        if (value[i] in 'A'..'Z') {
            hasUpper = true
            break
        }
    }
    if (!hasUpper) return value
    return buildString(value.length) {
        for (i in value.indices) {
            val ch = value[i]
            append(if (ch in 'A'..'Z') (ch.code + 32).toChar() else ch)
        }
    }
}

private fun isAsciiIdentifierChar(c: Int): Boolean =
    (c in 48..57) || (c in 65..90) || (c in 97..122) || c == 95 || c == 45 || c == 46

/** Returns true if [value] is a safe GenUI ASCII identifier (`1..=64` of `[A-Za-z0-9_.-]`, non-forbidden). */
fun isValidGenUiIdentifier(value: String): Boolean {
    if (value.isEmpty() || value.length > MAX_IDENTIFIER_CHARS) return false
    for (i in value.indices) if (!isAsciiIdentifierChar(value[i].code)) return false
    return !FORBIDDEN_KEYS.contains(asciiLowercase(value))
}

internal fun failValidation(code: String, message: String): Nothing {
    throw GenUiValidationException(code, message)
}

internal fun readJsonString(raw: GenUiJsonValue?): String? {
    val str = raw as? GenUiJsonValue.Str ?: return null
    if (str.hasLoneSurrogate) failValidation("invalid_json", "unpaired UTF-16 surrogate in JSON string")
    return str.value
}

internal fun readFiniteDouble(field: String, raw: GenUiJsonValue?): Double? {
    val num = raw as? GenUiJsonValue.Num ?: return null
    return num.value ?: failValidation("invalid_number", "$field number out of finite range: ${num.rawToken}")
}

internal fun readExactInt(field: String, raw: GenUiJsonValue?): Long? {
    val num = raw as? GenUiJsonValue.Num ?: return null
    if (num.value == null) failValidation("invalid_number", "$field number out of finite range: ${num.rawToken}")
    return num.exactInt
}

internal fun assertIdentifier(field: String, raw: GenUiJsonValue?): String =
    assertIdentifierString(
        field,
        readJsonString(raw) ?: failValidation("invalid_identifier", "$field must be 1..=$MAX_IDENTIFIER_CHARS ASCII characters"),
    )

internal fun assertIdentifierString(field: String, value: String): String {
    if (value.isEmpty() || value.length > MAX_IDENTIFIER_CHARS) {
        failValidation("invalid_identifier", "$field must be 1..=$MAX_IDENTIFIER_CHARS ASCII characters")
    }
    for (i in value.indices) {
        if (!isAsciiIdentifierChar(value[i].code)) {
            failValidation("invalid_identifier", "$field contains disallowed characters")
        }
    }
    if (FORBIDDEN_KEYS.contains(asciiLowercase(value))) {
        failValidation("forbidden_key", "$field uses a forbidden key")
    }
    return value
}

/** Unicode White_Space (25 scalars matching Rust `char::is_whitespace` & `text_vectors.json`). */
internal val GENUI_WHITE_SPACE_SCALARS: List<Int> =
    listOf(0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x20, 0x85, 0xA0, 0x1680) + (0x2000..0x200A).toList() +
        listOf(0x2028, 0x2029, 0x202F, 0x205F, 0x3000)

private val WHITE_SPACE_SCALAR_SET: Set<Int> = GENUI_WHITE_SPACE_SCALARS.toHashSet()
private fun isWhiteSpaceScalar(cp: Int) = cp in WHITE_SPACE_SCALAR_SET
private fun isProtocolRelativeBoundary(cp: Int) =
    isWhiteSpaceScalar(cp) || cp == 0xFEFF || cp == '('.code || cp == '"'.code || cp == '\''.code || cp == '='.code
private fun isAsciiHostChar(cp: Int) =
    cp in 'a'.code..'z'.code || cp in 'A'.code..'Z'.code || cp in '0'.code..'9'.code ||
        cp == '.'.code || cp == '-'.code || cp == '['.code || cp == ']'.code || cp == ':'.code
private fun isHostDot(cp: Int) = cp == '.'.code || cp == 0x3002 || cp == 0xFF0E || cp == 0xFF61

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

private fun hasUriScheme(lower: String): Boolean {
    val cps = lower.codePoints().toArray()
    if (cps.isEmpty() || !(cps[0] == 0x212A || cps[0] in 'a'.code..'z'.code || cps[0] in 'A'.code..'Z'.code)) return false
    for (k in 1 until cps.size) {
        val c = cps[k]
        if (c == ':'.code) return true
        val ok = c == 0x212A || c in 'a'.code..'z'.code || c in 'A'.code..'Z'.code ||
            c in '0'.code..'9'.code || c == '+'.code || c == '.'.code || c == '-'.code
        if (!ok) return false
    }
    return false
}

internal fun assertSafeText(field: String, raw: GenUiJsonValue?): String {
    val value = readJsonString(raw) ?: failValidation("invalid_string", "$field must be a string")
    if (value.codePointCount(0, value.length) > MAX_STRING_CHARS) {
        failValidation("string_too_long", "$field exceeds $MAX_STRING_CHARS chars")
    }
    if (value.indexOf('\u0000') >= 0) failValidation("invalid_control_char", "$field contains NUL byte")
    val lower = asciiLowercase(value)
    for (marker in EGRESS_AND_SCRIPT_MARKERS) {
        if (lower.contains(marker)) failValidation("egress_or_script_blocked", "$field contains disallowed token $marker")
    }
    if (hasProtocolRelativeUrl(lower)) {
        failValidation("egress_or_script_blocked", "$field contains protocol-relative URL marker")
    }
    return value
}

internal fun optionalSafeText(field: String, raw: GenUiJsonValue?): String? =
    if (raw == null || raw is GenUiJsonValue.Null) null else assertSafeText(field, raw)

internal fun optionalBool(field: String, raw: GenUiJsonValue?): Boolean? = when (raw) {
    null, is GenUiJsonValue.Null -> null
    is GenUiJsonValue.Bool -> raw.value
    else -> failValidation("invalid_boolean", "$field must be boolean")
}

internal fun <T> optionalEnum(field: String, raw: GenUiJsonValue?, parser: (String) -> T?): T? {
    if (raw == null || raw is GenUiJsonValue.Null) return null
    val str = readJsonString(raw) ?: failValidation("invalid_enum", "$field has invalid value")
    return parser(str) ?: failValidation("invalid_enum", "$field has invalid value")
}

internal fun optionalIdentifier(field: String, raw: GenUiJsonValue?): String? =
    if (raw == null || raw is GenUiJsonValue.Null) null else assertIdentifier(field, raw)

/** Validates a workspace-relative path for `open_file` matching Rust `validate_genui_relative_path`. */
fun validateGenUiRelativePath(raw: String): String {
    if (raw.isEmpty() || utf8ByteCountUpTo(raw, MAX_RELATIVE_PATH_BYTES) > MAX_RELATIVE_PATH_BYTES) {
        failValidation("invalid_path", "relativePath must be 1..=$MAX_RELATIVE_PATH_BYTES bytes")
    }
    for (i in raw.indices) {
        val code = raw[i].code
        if (code < 0x20 || code == 0x7f) failValidation("invalid_path", "relativePath contains control characters")
    }
    val normalized = raw.replace('\\', '/')
    val lower = asciiLowercase(normalized)
    if (normalized.startsWith("/") || normalized.startsWith("//") || lower.startsWith("file:") ||
        hasUriScheme(lower) || lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c")
    ) {
        failValidation("unsafe_path", "relativePath must be workspace-relative")
    }
    if (normalized.startsWith("~")) failValidation("unsafe_path", "relativePath cannot start with ~")
    if (normalized.length >= 2 && (normalized[0] in 'A'..'Z' || normalized[0] in 'a'..'z') && normalized[1] == ':') {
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
    is GenUiJsonValue.Num -> GenUiStateValue.Number(readFiniteDouble(field, raw)!!)
    is GenUiJsonValue.Str -> GenUiStateValue.Str(assertSafeText(field, raw))
    is GenUiJsonValue.Arr -> {
        if (raw.items.size > MAX_COLLECTION_ITEMS) failValidation("collection_too_large", "$field exceeds limit")
        GenUiStateValue.StringList(raw.items.mapIndexed { idx, entry -> assertSafeText("$field[$idx]", entry) })
    }
    else -> failValidation("invalid_state_value", "$field must be null, boolean, number, string, or string[]")
}

internal fun parseIntent(raw: GenUiJsonValue?): GenUiIntent {
    val obj = (raw as? GenUiJsonValue.Obj) ?: failValidation("invalid_intent", "intent must be an object")
    return when (val kind = readJsonString(obj.field("kind"))) {
        "send_prompt" -> GenUiIntent.SendPrompt(assertSafeText("send_prompt.promptTemplate", obj.field("promptTemplate")))
        "submit_form" -> {
            val fieldsArr = (obj.field("fields") as? GenUiJsonValue.Arr)?.items
                ?: failValidation("invalid_intent", "submit_form.fields must be an array")
            if (fieldsArr.size > MAX_STATE_ENTRIES) failValidation("collection_too_large", "submit_form.fields exceeds limit")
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
        "copy_text" -> GenUiIntent.CopyText(assertSafeText("copy_text.textTemplate", obj.field("textTemplate")))
        "open_file" -> {
            val rawPath = readJsonString(obj.field("relativePath"))
                ?: failValidation("invalid_path", "relativePath must be 1..=$MAX_RELATIVE_PATH_BYTES bytes")
            val lineRaw = obj.field("line")
            val line = if (lineRaw == null || lineRaw is GenUiJsonValue.Null) null else {
                val exact = readExactInt("open_file.line", lineRaw)
                if (exact == null || exact < 1L || exact > MAX_OPEN_FILE_LINE.toLong()) {
                    failValidation("invalid_line", "open_file.line must be a positive integer")
                }
                exact.toInt()
            }
            GenUiIntent.OpenFile(relativePath = validateGenUiRelativePath(rawPath), line = line)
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
    val obj = (raw as? GenUiJsonValue.Obj) ?: failValidation("invalid_binding", "binding must be an object")
    fun optState(field: String, v: GenUiJsonValue?): GenUiStateValue? =
        if (v == null || v is GenUiJsonValue.Null) null else parseStateValue(field, v)
    return when (val kind = readJsonString(obj.field("kind"))) {
        "value" -> GenUiStateBinding.Value(
            nodeId = assertIdentifier("binding.nodeId", obj.field("nodeId")),
            stateKey = assertIdentifier("binding.stateKey", obj.field("stateKey")),
            defaultValue = optState("binding.defaultValue", obj.field("defaultValue")),
        )
        "visibility", "disabled" -> {
            val op = optionalEnum("binding.op", obj.field("op"), GenUiConditionOp::fromWire)
                ?: failValidation("invalid_binding", "condition binding requires op")
            val nodeId = assertIdentifier("binding.nodeId", obj.field("nodeId"))
            val stateKey = assertIdentifier("binding.stateKey", obj.field("stateKey"))
            val compareTo = optState("binding.compareTo", obj.field("compareTo"))
            if (kind == "visibility") GenUiStateBinding.Visibility(nodeId, stateKey, op, compareTo)
            else GenUiStateBinding.Disabled(nodeId, stateKey, op, compareTo)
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
 * Parses and strictly validates a declarative GenUI interactive card JSON payload (zero-egress, CSP-safe).
 * Routes through Rust Wave-2 `rich_validate_genui_card_json` when bound, failing closed on rejection.
 */
fun parseGenUiCard(code: String, streaming: Boolean = false): GenUiParseResult {
    RustWave2RichContentAdapter.validateGenUiCardOrNull(code, streaming)?.let { return it }
    return try {
        val parsed = parseStrictGenUiJson(code)
        val obj = (parsed as? GenUiJsonValue.Obj) ?: failValidation("invalid_root", "card must be a JSON object")
        parseGenUiCardFromJsonObject(obj, streaming = streaming)
    } catch (e: GenUiValidationException) {
        GenUiParseResult.Failure(e.code, e.message, streaming && e.syntaxIncompleteEligible)
    }
}

internal fun parseGenUiCardFromJsonObject(obj: GenUiJsonValue.Obj, streaming: Boolean): GenUiParseResult {
    return try {
        if (readExactInt("version", obj.field("version")) != GENUI_PROTOCOL_VERSION.toLong()) {
            failValidation("unsupported_version", "expected version $GENUI_PROTOCOL_VERSION")
        }
        val cardId = assertIdentifier("cardId", obj.field("cardId"))
        val title = optionalSafeText("title", obj.field("title"))
        val subtitle = optionalSafeText("subtitle", obj.field("subtitle"))
        val dismissible = optionalBool("dismissible", obj.field("dismissible"))

        val initialState = LinkedHashMap<String, GenUiStateValue>()
        obj.field("initialState")?.let { rawState ->
            val stateObj = (rawState as? GenUiJsonValue.Obj) ?: failValidation("invalid_state", "initialState must be an object")
            if (stateObj.entries.size > MAX_STATE_ENTRIES) failValidation("too_many_state_entries", "initialState exceeds limit")
            for ((k, earlier) in stateObj.overwrittenValues) {
                earlier.forEach { checkGenUiSerdeContent("initialState.$k", it); checkGenUiStateValueShape("initialState.$k", it) }
            }
            for ((k, v) in stateObj.entries) {
                if (k in stateObj.keysWithLoneSurrogate) failValidation("invalid_json", "unpaired UTF-16 surrogate in initialState key")
                val safeKey = assertIdentifierString("initialState.key", k)
                checkGenUiSerdeContent("initialState.$safeKey", v)
                initialState[safeKey] = parseStateValue("initialState.$safeKey", v)
            }
        }

        val intents = LinkedHashMap<String, GenUiIntent>()
        obj.field("intents")?.let { rawIntents ->
            val intentsObj = (rawIntents as? GenUiJsonValue.Obj) ?: failValidation("invalid_intents", "intents must be an object")
            if (intentsObj.entries.size > MAX_INTENTS) failValidation("too_many_intents", "intents exceeds limit")
            for (earlier in intentsObj.overwrittenValues.values) {
                earlier.forEach { checkGenUiSerdeContent("intent", it); checkGenUiIntentShape(it) }
            }
            for ((k, v) in intentsObj.entries) {
                if (k in intentsObj.keysWithLoneSurrogate) failValidation("invalid_json", "unpaired UTF-16 surrogate in intent key")
                val safeId = assertIdentifierString("intent.id", k)
                checkGenUiSerdeContent("intent.$safeId", v)
                intents[safeId] = parseIntent(v)
            }
        }

        val bindings = ArrayList<GenUiStateBinding>()
        obj.field("bindings")?.let { rawBindings ->
            val items = (rawBindings as? GenUiJsonValue.Arr)?.items
            if (items == null || items.size > MAX_BINDINGS) failValidation("too_many_bindings", "bindings must be an array within bounds")
            for (b in items) {
                checkGenUiSerdeContent("binding", b)
                bindings.add(parseBinding(b))
            }
        }

        val rawRoot = obj.field("root")
        checkGenUiSerdeContent("root", rawRoot)
        val root = parseGenUiNode(rawRoot, depth = 1, counter = NodeCounter(), intents = intents)

        GenUiParseResult.Ok(
            GenUiCardSpec(GENUI_PROTOCOL_VERSION, cardId, title, subtitle, root, initialState, bindings, intents, dismissible),
        )
    } catch (e: GenUiValidationException) {
        GenUiParseResult.Failure(e.code, e.message, streaming && e.syntaxIncompleteEligible)
    }
}
