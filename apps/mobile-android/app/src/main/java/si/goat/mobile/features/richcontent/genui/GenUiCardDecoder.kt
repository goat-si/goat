package si.goat.mobile.features.richcontent.genui

import si.goat.mobile.features.richcontent.genui.GenUiJsonValue.Obj

/**
 * Maps the card JSON of an accepted Rust answer (`crates/goat2-contracts/src/genui/mod.rs`) to the models.
 * Rust owns the rules. A field that is missing or has another shape fails the whole card here.
 */
internal fun decodeGenUiCard(card: Obj): GenUiCardSpec = GenUiCardSpec(
    version = card.required("version", ::int),
    cardId = card.required("cardId", ::text),
    title = card.optional("title", ::text),
    subtitle = card.optional("subtitle", ::text),
    root = card.required("root", ::node),
    initialState = card.optional("initialState") { map(it, ::stateValue) }.orEmpty(),
    bindings = card.optional("bindings", list(::binding)).orEmpty(),
    intents = card.optional("intents") { map(it, ::intent) }.orEmpty(),
    dismissible = card.optional("dismissible", ::flag),
)

private fun mismatch(field: String): Nothing =
    throw GenUiValidationException("invalid_ffi_envelope", "Unexpected GenUI card field $field")

private fun <T : Any> Obj.optional(name: String, read: (GenUiJsonValue) -> T?): T? {
    val raw = entries[name]
    if (raw == null || raw is GenUiJsonValue.Null) return null
    return read(raw) ?: mismatch(name)
}

private fun <T : Any> Obj.required(name: String, read: (GenUiJsonValue) -> T?): T = optional(name, read) ?: mismatch(name)

private fun text(raw: GenUiJsonValue): String? = (raw as? GenUiJsonValue.Str)?.takeUnless { it.hasLoneSurrogate }?.value

private fun flag(raw: GenUiJsonValue): Boolean? = (raw as? GenUiJsonValue.Bool)?.value

private fun number(raw: GenUiJsonValue): Double? = (raw as? GenUiJsonValue.Num)?.value

private fun int(raw: GenUiJsonValue): Int? =
    (raw as? GenUiJsonValue.Num)?.exactInt?.takeIf { it in Int.MIN_VALUE..Int.MAX_VALUE }?.toInt()

private fun <T : Any> token(parse: (String) -> T?): (GenUiJsonValue) -> T? = { raw -> text(raw)?.let(parse) }

private fun <T : Any> record(read: Obj.() -> T): (GenUiJsonValue) -> T? = { raw -> (raw as? Obj)?.read() }

private fun <T : Any> list(read: (GenUiJsonValue) -> T?): (GenUiJsonValue) -> List<T>? = { raw ->
    (raw as? GenUiJsonValue.Arr)?.items?.map(read)?.takeIf { null !in it }?.filterNotNull()
}

private fun <T : Any> map(raw: GenUiJsonValue, read: (GenUiJsonValue) -> T?): Map<String, T>? =
    (raw as? Obj)?.entries?.mapValues { (key, value) -> read(value) ?: mismatch(key) }

private fun stateValue(raw: GenUiJsonValue): GenUiStateValue? = when (raw) {
    is GenUiJsonValue.Null -> GenUiStateValue.Null
    is GenUiJsonValue.Bool -> GenUiStateValue.Bool(raw.value)
    is GenUiJsonValue.Num -> number(raw)?.let(GenUiStateValue::Number)
    is GenUiJsonValue.Str -> text(raw)?.let(GenUiStateValue::Str)
    is GenUiJsonValue.Arr -> list(::text)(raw)?.let(GenUiStateValue::StringList)
    is Obj -> null
}

private fun intent(raw: GenUiJsonValue): GenUiIntent? = record {
    when (val kind = required("kind", ::text)) {
        "send_prompt" -> GenUiIntent.SendPrompt(required("promptTemplate", ::text))
        "submit_form" -> GenUiIntent.SubmitForm(optional("title", ::text), required("fields", list(::text)))
        "set_state" -> GenUiIntent.SetState(required("stateKey", ::text), entries["value"]?.let(::stateValue) ?: mismatch("value"))
        "reset_state" -> GenUiIntent.ResetState
        "copy_text" -> GenUiIntent.CopyText(required("textTemplate", ::text))
        "open_file" -> GenUiIntent.OpenFile(required("relativePath", ::text), optional("line", ::int))
        "run_command_proposal" -> GenUiIntent.RunCommandProposal(required("commandTemplate", ::text), optional("rationale", ::text))
        "dismiss" -> GenUiIntent.Dismiss
        else -> mismatch("intent kind $kind")
    }
}(raw)

private fun binding(raw: GenUiJsonValue): GenUiStateBinding? = record {
    when (val kind = required("kind", ::text)) {
        "value" -> GenUiStateBinding.Value(required("nodeId", ::text), required("stateKey", ::text), optional("defaultValue", ::stateValue))
        "visibility" -> GenUiStateBinding.Visibility(
            required("nodeId", ::text), required("stateKey", ::text), required("op", token(GenUiConditionOp::fromWire)), optional("compareTo", ::stateValue),
        )
        "disabled" -> GenUiStateBinding.Disabled(
            required("nodeId", ::text), required("stateKey", ::text), required("op", token(GenUiConditionOp::fromWire)), optional("compareTo", ::stateValue),
        )
        "text_template" -> GenUiStateBinding.TextTemplate(required("nodeId", ::text), required("template", ::text))
        "computed" -> GenUiStateBinding.Computed(
            required("targetKey", ::text), required("op", token(GenUiComputedOp::fromWire)),
            required("sourceKeys", list(::text)), optional("separator", ::text),
        )
        else -> mismatch("binding kind $kind")
    }
}(raw)

private val children = list(::node)

private val options = list(
    record { GenUiSelectOption(required("value", ::text), required("label", ::text), optional("description", ::text)) },
)

private val gap = token(GenUiSpacing::fromWire)
private val tone = token(GenUiTone::fromWire)

private fun node(raw: GenUiJsonValue): GenUiNode? = record {
    val id = required("id", ::text)
    when (val type = required("type", ::text)) {
        "stack" -> GenUiNode.Stack(
            id, optional("direction", token(GenUiDirection::fromWire)), optional("gap", gap), optional("align", token(GenUiAlign::fromWire)),
            optional("justify", token(GenUiJustify::fromWire)), optional("wrap", ::flag), required("children", children),
        )
        "grid" -> GenUiNode.Grid(id, required("columns", ::int), optional("gap", gap), required("children", children))
        "section" -> GenUiNode.Section(
            id, required("title", ::text), optional("collapsible", ::flag), optional("defaultCollapsed", ::flag), required("children", children),
        )
        "divider" -> GenUiNode.Divider(id, optional("label", ::text))
        "spacer" -> GenUiNode.Spacer(id, optional("size", gap))
        "tabs" -> GenUiNode.Tabs(
            id, optional("stateKey", ::text),
            required("tabs", list(record { GenUiTabItem(required("id", ::text), required("label", ::text), required("children", children)) })),
        )
        "heading" -> GenUiNode.Heading(id, required("text", ::text), optional("level", ::int))
        "text" -> GenUiNode.Text(id, required("text", ::text), optional("style", token(GenUiTextStyle::fromWire)), optional("tone", tone))
        "badge" -> GenUiNode.Badge(id, required("label", ::text), optional("tone", tone))
        "metric" -> GenUiNode.Metric(id, required("label", ::text), required("value", ::text), optional("delta", ::text), optional("unit", ::text))
        "key_value" -> GenUiNode.KeyValue(
            id, required("items", list(record { GenUiKeyValueItem(required("key", ::text), required("value", ::text), optional("mono", ::flag)) })),
        )
        "table" -> GenUiNode.Table(
            id,
            required("columns", list(record {
                GenUiTableColumn(required("key", ::text), required("label", ::text), optional("align", token(GenUiAlign::fromWire)), optional("numeric", ::flag))
            })),
            required("rows", list(list(::text))), optional("caption", ::text),
        )
        "code" -> GenUiNode.Code(id, required("code", ::text), optional("language", ::text), optional("copyable", ::flag))
        "progress" -> GenUiNode.Progress(id, required("value", ::number), optional("max", ::number), optional("label", ::text))
        "callout" -> GenUiNode.Callout(id, optional("title", ::text), required("body", ::text), optional("tone", tone))
        "list" -> GenUiNode.ListNode(
            id, optional("style", token(GenUiListStyle::fromWire)),
            required("items", list(record { GenUiListItem(required("text", ::text), optional("checked", ::flag)) })),
        )
        "button" -> GenUiNode.Button(
            id, required("label", ::text), required("intentId", ::text), optional("variant", token(GenUiButtonVariant::fromWire)), optional("disabled", ::flag),
        )
        "text_input" -> GenUiNode.TextInput(
            id, required("label", ::text), required("stateKey", ::text), optional("placeholder", ::text), optional("multiline", ::flag),
            optional("submitIntentId", ::text),
        )
        "select" -> GenUiNode.Select(id, required("label", ::text), required("stateKey", ::text), required("options", options))
        "toggle" -> GenUiNode.Toggle(id, required("label", ::text), required("stateKey", ::text), optional("description", ::text))
        "slider" -> GenUiNode.Slider(
            id, required("label", ::text), required("stateKey", ::text), required("min", ::number), required("max", ::number),
            optional("step", ::number), optional("unit", ::text),
        )
        "radio_group" -> GenUiNode.RadioGroup(id, required("label", ::text), required("stateKey", ::text), required("options", options))
        else -> mismatch("node type $type")
    }
}(raw)
