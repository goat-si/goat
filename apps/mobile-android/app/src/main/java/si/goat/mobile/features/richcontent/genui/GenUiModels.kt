package si.goat.mobile.features.richcontent.genui

/**
 * Declarative GenUI Interactive Card Protocol v1 data models and bounds.
 *
 * Pure Kotlin/JVM port of:
 * - Rust: `crates/goat2-contracts/src/genui/mod.rs`
 * - RN/TS: `packages/goat2-client/src/genui/validate.ts` and `packages/contracts-rs/src/generated/GenUi*.ts`
 */

const val GENUI_PROTOCOL_VERSION: Int = 1
const val MAX_CARD_BYTES: Int = 65_536
const val MAX_NODES: Int = 256
const val MAX_DEPTH: Int = 8
const val MAX_BINDINGS: Int = 128
const val MAX_INTENTS: Int = 64
const val MAX_STATE_ENTRIES: Int = 128
const val MAX_STRING_CHARS: Int = 4_096
const val MAX_COLLECTION_ITEMS: Int = 100
const val MAX_TABLE_COLUMNS: Int = 12
const val MAX_TABS: Int = 12
const val MAX_COMPUTED_SOURCES: Int = 16
const val MAX_IDENTIFIER_CHARS: Int = 64
const val MAX_RELATIVE_PATH_BYTES: Int = 512
const val MAX_RELATIVE_PATH_CHARS: Int = MAX_RELATIVE_PATH_BYTES
const val MAX_OPEN_FILE_LINE: Int = 1_000_000
const val MAX_GRID_COLUMNS: Int = 4
const val MAX_HEADING_LEVEL: Int = 3

/** Maximum JSON container nesting depth enforced by the JSON reader (matches `serde_json`'s recursion limit of 128). */
const val MAX_JSON_DEPTH: Int = 128
const val MAX_INTERPOLATED_CHARS: Int = 8_192

/**
 * Longest string a computed `join` binding stores. RN runtime.ts:129-133 has no cap, so chained joins on one
 * key grow the value up to 16-fold per binding (128 bindings allowed); Kotlin stops at the state string bound.
 */
const val MAX_COMPUTED_STRING_CHARS: Int = MAX_STRING_CHARS

const val GENUI_NODE_TYPE_COUNT: Int = 22
const val GENUI_STATE_BINDING_COUNT: Int = 5
const val GENUI_INTENT_KIND_COUNT: Int = 8

/** Closed layout spacing token (`crates/goat2-contracts/src/genui/mod.rs:77`). */
enum class GenUiSpacing(val wireName: String) {
    COMPACT("compact"),
    DEFAULT("default"),
    RELAXED("relaxed"),
    ;

    companion object {
        fun fromWire(value: String): GenUiSpacing? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed flex direction token for `stack` (`mod.rs:86`). */
enum class GenUiDirection(val wireName: String) {
    VERTICAL("vertical"),
    HORIZONTAL("horizontal"),
    ;

    companion object {
        fun fromWire(value: String): GenUiDirection? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed cross-axis alignment token (`mod.rs:94`). */
enum class GenUiAlign(val wireName: String) {
    START("start"),
    CENTER("center"),
    END("end"),
    STRETCH("stretch"),
    ;

    companion object {
        fun fromWire(value: String): GenUiAlign? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed main-axis justification token (`mod.rs:104`). */
enum class GenUiJustify(val wireName: String) {
    START("start"),
    CENTER("center"),
    END("end"),
    BETWEEN("between"),
    ;

    companion object {
        fun fromWire(value: String): GenUiJustify? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed semantic tone token (`mod.rs:114`). */
enum class GenUiTone(val wireName: String) {
    NEUTRAL("neutral"),
    MUTED("muted"),
    INFO("info"),
    DANGER("danger"),
    ;

    companion object {
        fun fromWire(value: String): GenUiTone? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed button visual variant token (`mod.rs:124`). */
enum class GenUiButtonVariant(val wireName: String) {
    PRIMARY("primary"),
    SECONDARY("secondary"),
    GHOST("ghost"),
    DANGER("danger"),
    ;

    companion object {
        fun fromWire(value: String): GenUiButtonVariant? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed text presentation style token (`mod.rs:134`). */
enum class GenUiTextStyle(val wireName: String) {
    BODY("body"),
    MUTED("muted"),
    CAPTION("caption"),
    MONO("mono"),
    ;

    companion object {
        fun fromWire(value: String): GenUiTextStyle? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed list display style token (`mod.rs:144`). */
enum class GenUiListStyle(val wireName: String) {
    UNORDERED("unordered"),
    ORDERED("ordered"),
    CHECKLIST("checklist"),
    ;

    companion object {
        fun fromWire(value: String): GenUiListStyle? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed predicate operators for conditional state bindings (`mod.rs:424`). */
enum class GenUiConditionOp(val wireName: String) {
    TRUTHY("truthy"),
    FALSY("falsy"),
    EQUALS("equals"),
    NOT_EQUALS("not_equals"),
    ;

    companion object {
        fun fromWire(value: String): GenUiConditionOp? = entries.firstOrNull { it.wireName == value }
    }
}

/** Closed deterministic pure operations for `computed` state bindings (`mod.rs:434`). */
enum class GenUiComputedOp(val wireName: String) {
    COUNT("count"),
    SUM("sum"),
    JOIN("join"),
    NOT("not"),
    EQUALS("equals"),
    GT("gt"),
    LT("lt"),
    ;

    companion object {
        fun fromWire(value: String): GenUiComputedOp? = entries.firstOrNull { it.wireName == value }
    }
}

/** Scalar or string-list value stored in local GenUI card state (`mod.rs:45`). */
sealed interface GenUiStateValue {
    data object Null : GenUiStateValue
    data class Bool(val value: Boolean) : GenUiStateValue
    data class Number(val value: Double) : GenUiStateValue
    data class Str(val value: String) : GenUiStateValue
    data class StringList(val items: List<String>) : GenUiStateValue
}

/** Top-level declarative GenUI Interactive Card document (`mod.rs:56`). */
data class GenUiCardSpec(
    val version: Int,
    val cardId: String,
    val title: String? = null,
    val subtitle: String? = null,
    val root: GenUiNode,
    val initialState: Map<String, GenUiStateValue> = emptyMap(),
    val bindings: List<GenUiStateBinding> = emptyList(),
    val intents: Map<String, GenUiIntent> = emptyMap(),
    val dismissible: Boolean? = null,
)

/** One tab pane inside a `tabs` node (`mod.rs:153`). */
data class GenUiTabItem(
    val id: String,
    val label: String,
    val children: List<GenUiNode>,
)

/** One key/value entry inside a `key_value` node (`mod.rs:162`). */
data class GenUiKeyValueItem(
    val key: String,
    val value: String,
    val mono: Boolean? = null,
)

/** One column header in a `table` node (`mod.rs:172`). */
data class GenUiTableColumn(
    val key: String,
    val label: String,
    val align: GenUiAlign? = null,
    val numeric: Boolean? = null,
)

/** One item in a `list` node (`mod.rs:184`). */
data class GenUiListItem(
    val text: String,
    val checked: Boolean? = null,
)

/** One choice option for `select` or `radio_group` (`mod.rs:193`). */
data class GenUiSelectOption(
    val value: String,
    val label: String,
    val description: String? = null,
)

/** All 22 declarative GenUI interactive card node types (`mod.rs:203`). */
sealed interface GenUiNode {
    val id: String

    // --- Layout & Structure (6) ---
    data class Stack(
        override val id: String,
        val direction: GenUiDirection? = null,
        val gap: GenUiSpacing? = null,
        val align: GenUiAlign? = null,
        val justify: GenUiJustify? = null,
        val wrap: Boolean? = null,
        val children: List<GenUiNode>,
    ) : GenUiNode

    data class Grid(
        override val id: String,
        val columns: Int,
        val gap: GenUiSpacing? = null,
        val children: List<GenUiNode>,
    ) : GenUiNode

    data class Section(
        override val id: String,
        val title: String,
        val collapsible: Boolean? = null,
        val defaultCollapsed: Boolean? = null,
        val children: List<GenUiNode>,
    ) : GenUiNode

    data class Divider(
        override val id: String,
        val label: String? = null,
    ) : GenUiNode

    data class Spacer(
        override val id: String,
        val size: GenUiSpacing? = null,
    ) : GenUiNode

    data class Tabs(
        override val id: String,
        val stateKey: String? = null,
        val tabs: List<GenUiTabItem>,
    ) : GenUiNode

    // --- Typography & Data Display (10) ---
    data class Heading(
        override val id: String,
        val text: String,
        val level: Int? = null,
    ) : GenUiNode

    data class Text(
        override val id: String,
        val text: String,
        val style: GenUiTextStyle? = null,
        val tone: GenUiTone? = null,
    ) : GenUiNode

    data class Badge(
        override val id: String,
        val label: String,
        val tone: GenUiTone? = null,
    ) : GenUiNode

    data class Metric(
        override val id: String,
        val label: String,
        val value: String,
        val delta: String? = null,
        val unit: String? = null,
    ) : GenUiNode

    data class KeyValue(
        override val id: String,
        val items: List<GenUiKeyValueItem>,
    ) : GenUiNode

    data class Table(
        override val id: String,
        val columns: List<GenUiTableColumn>,
        val rows: List<List<String>>,
        val caption: String? = null,
    ) : GenUiNode

    data class Code(
        override val id: String,
        val code: String,
        val language: String? = null,
        val copyable: Boolean? = null,
    ) : GenUiNode

    data class Progress(
        override val id: String,
        val value: Double,
        val max: Double? = null,
        val label: String? = null,
    ) : GenUiNode

    data class Callout(
        override val id: String,
        val title: String? = null,
        val body: String,
        val tone: GenUiTone? = null,
    ) : GenUiNode

    data class ListNode(
        override val id: String,
        val style: GenUiListStyle? = null,
        val items: List<GenUiListItem>,
    ) : GenUiNode

    // --- Interactive Controls (6) ---
    data class Button(
        override val id: String,
        val label: String,
        val intentId: String,
        val variant: GenUiButtonVariant? = null,
        val disabled: Boolean? = null,
    ) : GenUiNode

    data class TextInput(
        override val id: String,
        val label: String,
        val stateKey: String,
        val placeholder: String? = null,
        val multiline: Boolean? = null,
        val submitIntentId: String? = null,
    ) : GenUiNode

    data class Select(
        override val id: String,
        val label: String,
        val stateKey: String,
        val options: List<GenUiSelectOption>,
    ) : GenUiNode

    data class Toggle(
        override val id: String,
        val label: String,
        val stateKey: String,
        val description: String? = null,
    ) : GenUiNode

    data class Slider(
        override val id: String,
        val label: String,
        val stateKey: String,
        val min: Double,
        val max: Double,
        val step: Double? = null,
        val unit: String? = null,
    ) : GenUiNode

    data class RadioGroup(
        override val id: String,
        val label: String,
        val stateKey: String,
        val options: List<GenUiSelectOption>,
    ) : GenUiNode
}

/** All 5 declarative GenUI state binding kinds (`mod.rs:447`). */
sealed interface GenUiStateBinding {
    data class Value(
        val nodeId: String,
        val stateKey: String,
        val defaultValue: GenUiStateValue? = null,
    ) : GenUiStateBinding

    data class Visibility(
        val nodeId: String,
        val stateKey: String,
        val op: GenUiConditionOp,
        val compareTo: GenUiStateValue? = null,
    ) : GenUiStateBinding

    data class Disabled(
        val nodeId: String,
        val stateKey: String,
        val op: GenUiConditionOp,
        val compareTo: GenUiStateValue? = null,
    ) : GenUiStateBinding

    data class TextTemplate(
        val nodeId: String,
        val template: String,
    ) : GenUiStateBinding

    data class Computed(
        val targetKey: String,
        val op: GenUiComputedOp,
        val sourceKeys: List<String>,
        val separator: String? = null,
    ) : GenUiStateBinding
}

/** All 8 declarative GenUI typed intents (`mod.rs:491`). */
sealed interface GenUiIntent {
    data class SendPrompt(val promptTemplate: String) : GenUiIntent

    data class SubmitForm(
        val title: String? = null,
        val fields: List<String>,
    ) : GenUiIntent

    data class SetState(
        val stateKey: String,
        val value: GenUiStateValue,
    ) : GenUiIntent

    data object ResetState : GenUiIntent

    data class CopyText(val textTemplate: String) : GenUiIntent

    data class OpenFile(
        val relativePath: String,
        val line: Int? = null,
    ) : GenUiIntent

    data class RunCommandProposal(
        val commandTemplate: String,
        val rationale: String? = null,
    ) : GenUiIntent

    data object Dismiss : GenUiIntent
}

/** Result of [parseGenUiCard], mirroring RN `GenUiParseResult` (`validate.ts:75`). */
sealed interface GenUiParseResult {
    data class Ok(val spec: GenUiCardSpec) : GenUiParseResult

    data class Failure(
        val code: String,
        val message: String,
        val incomplete: Boolean = false,
    ) : GenUiParseResult
}

/** Typed validation exception thrown by [validateGenUiRelativePath] and internal validator checks. */
class GenUiValidationException(
    val code: String,
    override val message: String,
    internal val syntaxIncompleteEligible: Boolean = false,
) : IllegalArgumentException("$code: $message")
