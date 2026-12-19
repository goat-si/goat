package si.goat.mobile.features.richcontent.genui

/**
 * The shape checks serde makes while deserializing (contract mod.rs:44-50 GenUiStateValue, 491-531 GenUiIntent), without
 * the rules validate.rs applies afterwards. Used for the earlier occurrences of a key repeated inside initialState or
 * intents: serde deserializes every occurrence before the BTreeMap keeps the last one, and validate.rs only sees the
 * map it kept. So an overwritten value of the wrong shape fails the card, and one of the right shape is not validated.
 */
internal fun checkGenUiStateValueShape(field: String, raw: GenUiJsonValue) {
    when (raw) {
        is GenUiJsonValue.Null, is GenUiJsonValue.Bool -> Unit
        is GenUiJsonValue.Num -> readFiniteDouble(field, raw)
        is GenUiJsonValue.Str -> readJsonString(raw)
        is GenUiJsonValue.Arr -> raw.items.forEach { item ->
            readJsonString(item)
                ?: failValidation("invalid_state_value", "$field must be null, boolean, number, string, or string[]")
        }
        is GenUiJsonValue.Obj ->
            failValidation("invalid_state_value", "$field must be null, boolean, number, string, or string[]")
    }
}

/** The serde shape of one GenUiIntent (internally tagged by kind; unknown fields ignored, known ones typed). */
internal fun checkGenUiIntentShape(raw: GenUiJsonValue) {
    val obj = raw as? GenUiJsonValue.Obj ?: failValidation("invalid_intent", "intent must be an object")
    fun required(name: String) {
        readJsonString(obj.field(name)) ?: failValidation("invalid_intent", "intent.$name must be a string")
    }
    fun optional(name: String) {
        val value = obj.field(name)
        if (value == null || value is GenUiJsonValue.Null) return
        readJsonString(value) ?: failValidation("invalid_intent", "intent.$name must be a string")
    }
    when (val kind = readJsonString(obj.field("kind"))) {
        "send_prompt" -> required("promptTemplate")
        "submit_form" -> {
            optional("title")
            val fields = (obj.field("fields") as? GenUiJsonValue.Arr)?.items
                ?: failValidation("invalid_intent", "submit_form.fields must be an array")
            fields.forEach { readJsonString(it) ?: failValidation("invalid_intent", "submit_form.fields must hold strings") }
        }
        "set_state" -> {
            required("stateKey")
            val value = obj.field("value") ?: failValidation("invalid_state_value", "set_state.value is required")
            checkGenUiStateValueShape("set_state.value", value)
        }
        "copy_text" -> required("textTemplate")
        "open_file" -> {
            required("relativePath")
            val line = obj.field("line")
            if (line != null && line !is GenUiJsonValue.Null) {
                // Option<u32>: integer syntax in 0..=u32::MAX (validate.rs then requires 1..=1_000_000).
                val exact = readExactInt("open_file.line", line)
                if (exact == null || exact < 0L || exact > U32_MAX) {
                    failValidation("invalid_line", "open_file.line must be an unsigned 32-bit integer")
                }
            }
        }
        "run_command_proposal" -> {
            required("commandTemplate")
            optional("rationale")
        }
        "reset_state", "dismiss" -> Unit
        else -> failValidation("unknown_intent_kind", "unsupported intent kind: $kind")
    }
}

private const val U32_MAX: Long = 4_294_967_295L

/**
 * serde buffers a value it deserializes with deserialize_any into Content before picking a type: the internally
 * tagged enums GenUiNode, GenUiStateBinding and GenUiIntent (mod.rs:200-203, 488-491; serde private/de.rs
 * TaggedContentVisitor) and the untagged GenUiStateValue (mod.rs:44-50). Buffering parses every key and value in the
 * subtree, unknown fields and repeated keys included, so an out-of-range number or an unpaired surrogate anywhere in it
 * fails the card. Only unknown fields of the card struct itself are skipped unparsed (serde_json ignore_value).
 */
internal fun checkGenUiSerdeContent(field: String, raw: GenUiJsonValue?, depth: Int = 0) {
    if (raw == null) return
    if (depth > MAX_JSON_DEPTH) failValidation("invalid_json", "$field nests deeper than $MAX_JSON_DEPTH")
    when (raw) {
        is GenUiJsonValue.Num -> readFiniteDouble(field, raw)
        is GenUiJsonValue.Str -> readJsonString(raw)
        is GenUiJsonValue.Arr -> raw.items.forEach { checkGenUiSerdeContent(field, it, depth + 1) }
        is GenUiJsonValue.Obj -> {
            if (raw.keysWithLoneSurrogate.isNotEmpty()) {
                failValidation("invalid_json", "unpaired UTF-16 surrogate in a $field key")
            }
            raw.entries.values.forEach { checkGenUiSerdeContent(field, it, depth + 1) }
            raw.overwrittenValues.values.forEach { earlier ->
                earlier.forEach { checkGenUiSerdeContent(field, it, depth + 1) }
            }
        }
        is GenUiJsonValue.Null, is GenUiJsonValue.Bool -> Unit
    }
}
