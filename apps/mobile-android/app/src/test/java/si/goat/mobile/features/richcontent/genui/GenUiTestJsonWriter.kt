package si.goat.mobile.features.richcontent.genui

import kotlin.math.abs
import kotlin.math.truncate
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail

/**
 * Test-only JSON serializer for GenUI v1 models that matches Rust `serde_json` output for
 * `crates/goat2-contracts/src/genui/mod.rs`:
 * - camelCase struct field names
 * - `"type"` tag on [GenUiNode], `"kind"` tag on [GenUiStateBinding] and [GenUiIntent]
 * - snake_case enum wire names
 * - optional fields omitted when `null` (`skip_serializing_if = "Option::is_none"`)
 * - empty `initialState`, `bindings`, and `intents` omitted (`skip_serializing_if = "is_empty"`)
 */
internal object GenUiTestJsonWriter {

    fun writeCard(spec: GenUiCardSpec): String = buildObject {
        field("version", spec.version.toString())
        field("cardId", quote(spec.cardId))
        spec.title?.let { field("title", quote(it)) }
        spec.subtitle?.let { field("subtitle", quote(it)) }
        field("root", writeNode(spec.root))
        if (spec.initialState.isNotEmpty()) {
            field(
                "initialState",
                buildObject {
                    for ((k, v) in spec.initialState) field(k, writeStateValue(v))
                },
            )
        }
        if (spec.bindings.isNotEmpty()) {
            field("bindings", writeArray(spec.bindings) { writeBinding(it) })
        }
        if (spec.intents.isNotEmpty()) {
            field(
                "intents",
                buildObject {
                    for ((k, v) in spec.intents) field(k, writeIntent(v))
                },
            )
        }
        spec.dismissible?.let { field("dismissible", it.toString()) }
    }

    fun writeStateValue(value: GenUiStateValue): String = when (value) {
        GenUiStateValue.Null -> "null"
        is GenUiStateValue.Bool -> value.value.toString()
        is GenUiStateValue.Number -> writeNumber(value.value)
        is GenUiStateValue.Str -> quote(value.value)
        is GenUiStateValue.StringList -> writeArray(value.items) { quote(it) }
    }

    fun writeNode(node: GenUiNode): String = when (node) {
        is GenUiNode.Stack -> buildObject {
            field("type", quote("stack"))
            field("id", quote(node.id))
            node.direction?.let { field("direction", quote(it.wireName)) }
            node.gap?.let { field("gap", quote(it.wireName)) }
            node.align?.let { field("align", quote(it.wireName)) }
            node.justify?.let { field("justify", quote(it.wireName)) }
            node.wrap?.let { field("wrap", it.toString()) }
            field("children", writeArray(node.children) { writeNode(it) })
        }
        is GenUiNode.Grid -> buildObject {
            field("type", quote("grid"))
            field("id", quote(node.id))
            field("columns", node.columns.toString())
            node.gap?.let { field("gap", quote(it.wireName)) }
            field("children", writeArray(node.children) { writeNode(it) })
        }
        is GenUiNode.Section -> buildObject {
            field("type", quote("section"))
            field("id", quote(node.id))
            field("title", quote(node.title))
            node.collapsible?.let { field("collapsible", it.toString()) }
            node.defaultCollapsed?.let { field("defaultCollapsed", it.toString()) }
            field("children", writeArray(node.children) { writeNode(it) })
        }
        is GenUiNode.Divider -> buildObject {
            field("type", quote("divider"))
            field("id", quote(node.id))
            node.label?.let { field("label", quote(it)) }
        }
        is GenUiNode.Spacer -> buildObject {
            field("type", quote("spacer"))
            field("id", quote(node.id))
            node.size?.let { field("size", quote(it.wireName)) }
        }
        is GenUiNode.Tabs -> buildObject {
            field("type", quote("tabs"))
            field("id", quote(node.id))
            node.stateKey?.let { field("stateKey", quote(it)) }
            field("tabs", writeArray(node.tabs) { writeTabItem(it) })
        }
        is GenUiNode.Heading -> buildObject {
            field("type", quote("heading"))
            field("id", quote(node.id))
            field("text", quote(node.text))
            node.level?.let { field("level", it.toString()) }
        }
        is GenUiNode.Text -> buildObject {
            field("type", quote("text"))
            field("id", quote(node.id))
            field("text", quote(node.text))
            node.style?.let { field("style", quote(it.wireName)) }
            node.tone?.let { field("tone", quote(it.wireName)) }
        }
        is GenUiNode.Badge -> buildObject {
            field("type", quote("badge"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            node.tone?.let { field("tone", quote(it.wireName)) }
        }
        is GenUiNode.Metric -> buildObject {
            field("type", quote("metric"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            field("value", quote(node.value))
            node.delta?.let { field("delta", quote(it)) }
            node.unit?.let { field("unit", quote(it)) }
        }
        is GenUiNode.KeyValue -> buildObject {
            field("type", quote("key_value"))
            field("id", quote(node.id))
            field("items", writeArray(node.items) { writeKeyValueItem(it) })
        }
        is GenUiNode.Table -> buildObject {
            field("type", quote("table"))
            field("id", quote(node.id))
            field("columns", writeArray(node.columns) { writeTableColumn(it) })
            field("rows", writeArray(node.rows) { row -> writeArray(row) { quote(it) } })
            node.caption?.let { field("caption", quote(it)) }
        }
        is GenUiNode.Code -> buildObject {
            field("type", quote("code"))
            field("id", quote(node.id))
            field("code", quote(node.code))
            node.language?.let { field("language", quote(it)) }
            node.copyable?.let { field("copyable", it.toString()) }
        }
        is GenUiNode.Progress -> buildObject {
            field("type", quote("progress"))
            field("id", quote(node.id))
            field("value", writeNumber(node.value))
            node.max?.let { field("max", writeNumber(it)) }
            node.label?.let { field("label", quote(it)) }
        }
        is GenUiNode.Callout -> buildObject {
            field("type", quote("callout"))
            field("id", quote(node.id))
            node.title?.let { field("title", quote(it)) }
            field("body", quote(node.body))
            node.tone?.let { field("tone", quote(it.wireName)) }
        }
        is GenUiNode.ListNode -> buildObject {
            field("type", quote("list"))
            field("id", quote(node.id))
            node.style?.let { field("style", quote(it.wireName)) }
            field("items", writeArray(node.items) { writeListItem(it) })
        }
        is GenUiNode.Button -> buildObject {
            field("type", quote("button"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            field("intentId", quote(node.intentId))
            node.variant?.let { field("variant", quote(it.wireName)) }
            node.disabled?.let { field("disabled", it.toString()) }
        }
        is GenUiNode.TextInput -> buildObject {
            field("type", quote("text_input"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            field("stateKey", quote(node.stateKey))
            node.placeholder?.let { field("placeholder", quote(it)) }
            node.multiline?.let { field("multiline", it.toString()) }
            node.submitIntentId?.let { field("submitIntentId", quote(it)) }
        }
        is GenUiNode.Select -> buildObject {
            field("type", quote("select"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            field("stateKey", quote(node.stateKey))
            field("options", writeArray(node.options) { writeSelectOption(it) })
        }
        is GenUiNode.Toggle -> buildObject {
            field("type", quote("toggle"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            field("stateKey", quote(node.stateKey))
            node.description?.let { field("description", quote(it)) }
        }
        is GenUiNode.Slider -> buildObject {
            field("type", quote("slider"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            field("stateKey", quote(node.stateKey))
            field("min", writeNumber(node.min))
            field("max", writeNumber(node.max))
            node.step?.let { field("step", writeNumber(it)) }
            node.unit?.let { field("unit", quote(it)) }
        }
        is GenUiNode.RadioGroup -> buildObject {
            field("type", quote("radio_group"))
            field("id", quote(node.id))
            field("label", quote(node.label))
            field("stateKey", quote(node.stateKey))
            field("options", writeArray(node.options) { writeSelectOption(it) })
        }
    }

    fun writeBinding(binding: GenUiStateBinding): String = when (binding) {
        is GenUiStateBinding.Value -> buildObject {
            field("kind", quote("value"))
            field("nodeId", quote(binding.nodeId))
            field("stateKey", quote(binding.stateKey))
            binding.defaultValue?.let { field("defaultValue", writeStateValue(it)) }
        }
        is GenUiStateBinding.Visibility -> buildObject {
            field("kind", quote("visibility"))
            field("nodeId", quote(binding.nodeId))
            field("stateKey", quote(binding.stateKey))
            field("op", quote(binding.op.wireName))
            binding.compareTo?.let { field("compareTo", writeStateValue(it)) }
        }
        is GenUiStateBinding.Disabled -> buildObject {
            field("kind", quote("disabled"))
            field("nodeId", quote(binding.nodeId))
            field("stateKey", quote(binding.stateKey))
            field("op", quote(binding.op.wireName))
            binding.compareTo?.let { field("compareTo", writeStateValue(it)) }
        }
        is GenUiStateBinding.TextTemplate -> buildObject {
            field("kind", quote("text_template"))
            field("nodeId", quote(binding.nodeId))
            field("template", quote(binding.template))
        }
        is GenUiStateBinding.Computed -> buildObject {
            field("kind", quote("computed"))
            field("targetKey", quote(binding.targetKey))
            field("op", quote(binding.op.wireName))
            field("sourceKeys", writeArray(binding.sourceKeys) { quote(it) })
            binding.separator?.let { field("separator", quote(it)) }
        }
    }

    fun writeIntent(intent: GenUiIntent): String = when (intent) {
        is GenUiIntent.SendPrompt -> buildObject {
            field("kind", quote("send_prompt"))
            field("promptTemplate", quote(intent.promptTemplate))
        }
        is GenUiIntent.SubmitForm -> buildObject {
            field("kind", quote("submit_form"))
            intent.title?.let { field("title", quote(it)) }
            field("fields", writeArray(intent.fields) { quote(it) })
        }
        is GenUiIntent.SetState -> buildObject {
            field("kind", quote("set_state"))
            field("stateKey", quote(intent.stateKey))
            field("value", writeStateValue(intent.value))
        }
        GenUiIntent.ResetState -> buildObject {
            field("kind", quote("reset_state"))
        }
        is GenUiIntent.CopyText -> buildObject {
            field("kind", quote("copy_text"))
            field("textTemplate", quote(intent.textTemplate))
        }
        is GenUiIntent.OpenFile -> buildObject {
            field("kind", quote("open_file"))
            field("relativePath", quote(intent.relativePath))
            intent.line?.let { field("line", it.toString()) }
        }
        is GenUiIntent.RunCommandProposal -> buildObject {
            field("kind", quote("run_command_proposal"))
            field("commandTemplate", quote(intent.commandTemplate))
            intent.rationale?.let { field("rationale", quote(it)) }
        }
        GenUiIntent.Dismiss -> buildObject {
            field("kind", quote("dismiss"))
        }
    }

    private fun writeTabItem(tab: GenUiTabItem): String = buildObject {
        field("id", quote(tab.id))
        field("label", quote(tab.label))
        field("children", writeArray(tab.children) { writeNode(it) })
    }

    private fun writeKeyValueItem(item: GenUiKeyValueItem): String = buildObject {
        field("key", quote(item.key))
        field("value", quote(item.value))
        item.mono?.let { field("mono", it.toString()) }
    }

    private fun writeTableColumn(col: GenUiTableColumn): String = buildObject {
        field("key", quote(col.key))
        field("label", quote(col.label))
        col.align?.let { field("align", quote(it.wireName)) }
        col.numeric?.let { field("numeric", it.toString()) }
    }

    private fun writeListItem(item: GenUiListItem): String = buildObject {
        field("text", quote(item.text))
        item.checked?.let { field("checked", it.toString()) }
    }

    private fun writeSelectOption(opt: GenUiSelectOption): String = buildObject {
        field("value", quote(opt.value))
        field("label", quote(opt.label))
        opt.description?.let { field("description", quote(it)) }
    }

    private fun writeNumber(value: Double): String {
        require(value.isFinite()) { "Cannot serialize non-finite double: $value" }
        if (value == 0.0) return "0"
        if (value == truncate(value) && abs(value) <= 9_007_199_254_740_991.0) {
            return value.toLong().toString()
        }
        return value.toString()
    }

    private fun quote(value: String): String {
        val sb = StringBuilder(value.length + 2)
        sb.append('"')
        for (ch in value) {
            when (ch) {
                '"' -> sb.append("\\\"")
                '\\' -> sb.append("\\\\")
                '\b' -> sb.append("\\b")
                '\u000C' -> sb.append("\\f")
                '\n' -> sb.append("\\n")
                '\r' -> sb.append("\\r")
                '\t' -> sb.append("\\t")
                else -> if (ch.code < 0x20) {
                    sb.append("\\u%04x".format(ch.code))
                } else {
                    sb.append(ch)
                }
            }
        }
        sb.append('"')
        return sb.toString()
    }

    private class ObjectBuilder {
        private val fields = ArrayList<String>()
        fun field(name: String, rawJsonValue: String) {
            fields.add("${quote(name)}:$rawJsonValue")
        }
        fun build(): String = fields.joinToString(separator = ",", prefix = "{", postfix = "}")
    }

    private fun buildObject(block: ObjectBuilder.() -> Unit): String =
        ObjectBuilder().apply(block).build()

    private fun <T> writeArray(items: List<T>, encode: (T) -> String): String =
        items.joinToString(separator = ",", prefix = "[", postfix = "]", transform = encode)
}

internal fun assertJsonStructurallyEqual(path: String, expected: GenUiJsonValue, actual: GenUiJsonValue) {
    when {
        expected is GenUiJsonValue.Null && actual is GenUiJsonValue.Null -> Unit
        expected is GenUiJsonValue.Bool && actual is GenUiJsonValue.Bool ->
            assertEquals(path, expected.value, actual.value)
        expected is GenUiJsonValue.Str && actual is GenUiJsonValue.Str ->
            assertEquals(path, expected.value, actual.value)
        expected is GenUiJsonValue.Num && actual is GenUiJsonValue.Num -> {
            val ev: Double? = expected.value
            val av: Double? = actual.value
            assertTrue("$path: expected finite numbers, got $expected vs $actual", ev != null && av != null && ev == av)
        }
        expected is GenUiJsonValue.Arr && actual is GenUiJsonValue.Arr -> {
            assertEquals("$path length", expected.items.size, actual.items.size)
            for (i in expected.items.indices) {
                assertJsonStructurallyEqual("$path[$i]", expected.items[i], actual.items[i])
            }
        }
        expected is GenUiJsonValue.Obj && actual is GenUiJsonValue.Obj -> {
            assertEquals("$path keys", expected.entries.keys, actual.entries.keys)
            for (key in expected.entries.keys) {
                assertJsonStructurallyEqual("$path.$key", expected.entries.getValue(key), actual.entries.getValue(key))
            }
        }
        else -> fail("$path: mismatched JSON types expected=$expected actual=$actual")
    }
}
