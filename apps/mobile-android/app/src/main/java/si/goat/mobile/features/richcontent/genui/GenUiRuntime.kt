package si.goat.mobile.features.richcontent.genui

import kotlin.math.abs
import kotlin.math.truncate

/**
 * Pure Zone-A deterministic state engine, 5-binding evaluator, and 8-intent resolver
 * for GenUI Interactive Cards.
 *
 * Mirrors RN `packages/goat2-client/src/genui/runtime.ts`.
 */

data class GenUiCardState(
    val values: Map<String, GenUiStateValue>,
    val dismissed: Boolean,
)

sealed interface GenUiStateAction {
    data class Set(val key: String, val value: GenUiStateValue) : GenUiStateAction
    data object Reset : GenUiStateAction
    data object Dismiss : GenUiStateAction
}

data class GenUiEvaluatedBindings(
    val values: Map<String, GenUiStateValue>,
    val hiddenNodeIds: Set<String>,
    val disabledNodeIds: Set<String>,
    val textOverrides: Map<String, String>,
    val valueKeyByNodeId: Map<String, String>,
)

sealed interface GenUiResolvedIntent {
    data class SendPrompt(val text: String) : GenUiResolvedIntent
    data class SubmitForm(
        val title: String? = null,
        val payload: Map<String, GenUiStateValue>,
        val summaryText: String,
    ) : GenUiResolvedIntent
    data class SetState(val stateKey: String, val value: GenUiStateValue) : GenUiResolvedIntent
    data object ResetState : GenUiResolvedIntent
    data class CopyText(val text: String) : GenUiResolvedIntent
    data class OpenFile(val relativePath: String, val line: Int? = null) : GenUiResolvedIntent
    data class RunCommandProposal(val command: String, val rationale: String? = null) : GenUiResolvedIntent
    data object Dismiss : GenUiResolvedIntent
}

private val TEMPLATE_TOKEN_REGEX = Regex("""\{\{\s*([A-Za-z0-9_.-]{1,64})\s*\}\}""")
private val CONTROL_CHAR_STRIP_REGEX = Regex("""[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F]""")

private fun cloneSafeState(entries: Map<String, GenUiStateValue>): LinkedHashMap<String, GenUiStateValue> {
    val out = LinkedHashMap<String, GenUiStateValue>()
    for ((key, value) in entries) {
        if (!isValidGenUiIdentifier(key)) continue
        out[key] = cloneStateValue(value)
    }
    return out
}

private fun cloneStateValue(value: GenUiStateValue): GenUiStateValue = when (value) {
    is GenUiStateValue.StringList -> GenUiStateValue.StringList(value.items.toList())
    else -> value
}

private fun ownStateValue(values: Map<String, GenUiStateValue>, key: String): GenUiStateValue? {
    if (!isValidGenUiIdentifier(key)) return null
    return values[key]
}

private fun formatJsNumber(value: Double): String {
    if (!value.isFinite()) return ""
    if (value == 0.0) return "0"
    if (value == truncate(value) && abs(value) <= 9_007_199_254_740_991.0) {
        return value.toLong().toString()
    }
    return value.toString()
}

private fun stripControlChars(text: String): String = text.replace(CONTROL_CHAR_STRIP_REGEX, "")

/** Formats a scalar state value into safe plain text without control characters (`runtime.ts:55-61`). */
private fun formatStateScalar(value: GenUiStateValue?): String = when (value) {
    null, GenUiStateValue.Null -> ""
    is GenUiStateValue.Bool -> if (value.value) "true" else "false"
    is GenUiStateValue.Number -> formatJsNumber(value.value)
    is GenUiStateValue.StringList -> stripControlChars(value.items.joinToString(", "))
    is GenUiStateValue.Str -> stripControlChars(value.value)
}

/** Safe plain-text `{{key}}` template interpolation (no eval, no HTML, bounded at 8,192 chars) (`runtime.ts:64-74`). */
fun interpolateGenUiTemplate(
    template: String,
    values: Map<String, GenUiStateValue>,
): String {
    // Same output as RN (replace every token, strip control chars, keep the first 8,192 chars), built
    // piece by piece so a template of many tokens never allocates more than the cap.
    val out = StringBuilder()
    var cursor = 0
    for (match in TEMPLATE_TOKEN_REGEX.findAll(template)) {
        if (out.length >= MAX_INTERPOLATED_CHARS) break
        appendCapped(out, stripControlChars(template.substring(cursor, match.range.first)), MAX_INTERPOLATED_CHARS)
        appendCapped(out, stripControlChars(formatStateScalar(ownStateValue(values, match.groupValues[1]))), MAX_INTERPOLATED_CHARS)
        cursor = match.range.last + 1
    }
    if (out.length < MAX_INTERPOLATED_CHARS) {
        appendCapped(out, stripControlChars(template.substring(cursor)), MAX_INTERPOLATED_CHARS)
    }
    return out.toString()
}

/** Appends [piece] to [out] without passing [cap] chars (RN's `slice(0, cap)` cuts by UTF-16 unit too). */
private fun appendCapped(out: StringBuilder, piece: String, cap: Int) {
    val room = cap - out.length
    if (room <= 0) return
    if (piece.length <= room) out.append(piece) else out.append(piece, 0, room)
}

private fun isTruthyValue(value: GenUiStateValue?): Boolean = when (value) {
    null, GenUiStateValue.Null -> false
    is GenUiStateValue.Bool -> value.value
    is GenUiStateValue.Number -> value.value != 0.0 && value.value.isFinite()
    is GenUiStateValue.Str -> value.value.trim().isNotEmpty()
    is GenUiStateValue.StringList -> value.items.isNotEmpty()
}

private fun valuesEqual(left: GenUiStateValue?, right: GenUiStateValue?): Boolean {
    if (left === right) return true
    if (left == null || right == null) return false
    return when {
        left is GenUiStateValue.Number && right is GenUiStateValue.Number -> left.value == right.value
        left is GenUiStateValue.StringList && right is GenUiStateValue.StringList -> left.items == right.items
        else -> left == right
    }
}

private fun evalCondition(
    op: GenUiConditionOp,
    current: GenUiStateValue?,
    compareTo: GenUiStateValue?,
): Boolean = when (op) {
    GenUiConditionOp.TRUTHY -> isTruthyValue(current)
    GenUiConditionOp.FALSY -> !isTruthyValue(current)
    GenUiConditionOp.EQUALS -> valuesEqual(current, compareTo)
    GenUiConditionOp.NOT_EQUALS -> !valuesEqual(current, compareTo)
}

private fun toJsNumber(value: GenUiStateValue?): Double = when (value) {
    null -> Double.NaN
    GenUiStateValue.Null -> 0.0
    is GenUiStateValue.Bool -> if (value.value) 1.0 else 0.0
    is GenUiStateValue.Number -> value.value
    is GenUiStateValue.Str -> {
        val trimmed = value.value.trim()
        if (trimmed.isEmpty()) 0.0 else trimmed.toDoubleOrNull() ?: Double.NaN
    }
    is GenUiStateValue.StringList -> when (value.items.size) {
        0 -> 0.0
        1 -> {
            val trimmed = value.items[0].trim()
            if (trimmed.isEmpty()) 0.0 else trimmed.toDoubleOrNull() ?: Double.NaN
        }
        else -> Double.NaN
    }
}

private fun evalComputed(
    op: GenUiComputedOp,
    sourceValues: List<GenUiStateValue?>,
    separator: String?,
): GenUiStateValue = when (op) {
    GenUiComputedOp.COUNT -> {
        var acc = 0.0
        for (value in sourceValues) {
            acc += when (value) {
                is GenUiStateValue.StringList -> value.items.size.toDouble()
                else -> if (isTruthyValue(value)) 1.0 else 0.0
            }
        }
        GenUiStateValue.Number(acc)
    }
    GenUiComputedOp.SUM -> {
        var acc = 0.0
        for (value in sourceValues) {
            when (value) {
                is GenUiStateValue.Number -> if (value.value.isFinite()) acc += value.value
                is GenUiStateValue.Str -> {
                    val parsed = value.value.trim().toDoubleOrNull()
                    if (parsed != null && parsed.isFinite()) acc += parsed
                }
                else -> Unit
            }
        }
        GenUiStateValue.Number(acc)
    }
    GenUiComputedOp.JOIN -> {
        val joiner = separator ?: ", "
        val out = StringBuilder()
        var first = true
        for (value in sourceValues) {
            if (out.length >= MAX_COMPUTED_STRING_CHARS) break
            val text = formatStateScalar(value)
            if (text.isEmpty()) continue
            if (!first) appendCapped(out, joiner, MAX_COMPUTED_STRING_CHARS)
            appendCapped(out, text, MAX_COMPUTED_STRING_CHARS)
            first = false
        }
        GenUiStateValue.Str(out.toString())
    }
    GenUiComputedOp.NOT -> GenUiStateValue.Bool(!isTruthyValue(sourceValues.firstOrNull()))
    GenUiComputedOp.EQUALS -> GenUiStateValue.Bool(
        sourceValues.size >= 2 && valuesEqual(sourceValues[0], sourceValues[1]),
    )
    GenUiComputedOp.GT -> {
        val a = toJsNumber(sourceValues.getOrNull(0))
        val b = toJsNumber(sourceValues.getOrNull(1))
        GenUiStateValue.Bool(a.isFinite() && b.isFinite() && a > b)
    }
    GenUiComputedOp.LT -> {
        val a = toJsNumber(sourceValues.getOrNull(0))
        val b = toJsNumber(sourceValues.getOrNull(1))
        GenUiStateValue.Bool(a.isFinite() && b.isFinite() && a < b)
    }
}

/** Creates initial local state for a GenUI card (applying `initialState` + `value` binding defaults) (`runtime.ts:152-166`). */
fun createGenUiCardState(spec: GenUiCardSpec): GenUiCardState {
    val values = cloneSafeState(spec.initialState)
    for (binding in spec.bindings) {
        if (binding is GenUiStateBinding.Value &&
            binding.defaultValue != null &&
            isValidGenUiIdentifier(binding.stateKey) &&
            ownStateValue(values, binding.stateKey) == null
        ) {
            values[binding.stateKey] = cloneStateValue(binding.defaultValue)
        }
    }
    return GenUiCardState(values = values, dismissed = false)
}

/** Pure state reducer for local GenUI card interactions (`runtime.ts:169-186`). */
fun reduceGenUiCardState(
    spec: GenUiCardSpec,
    state: GenUiCardState,
    action: GenUiStateAction,
): GenUiCardState = when (action) {
    is GenUiStateAction.Set -> {
        if (!isValidGenUiIdentifier(action.key)) {
            state
        } else {
            val next = cloneSafeState(state.values)
            next[action.key] = cloneStateValue(action.value)
            state.copy(values = next)
        }
    }
    GenUiStateAction.Reset -> createGenUiCardState(spec)
    GenUiStateAction.Dismiss -> state.copy(dismissed = true)
}

/** Evaluates all 5 declarative binding kinds in 3 ordered deterministic cycle-free passes (`runtime.ts:189-232`). */
fun evaluateGenUiBindings(
    spec: GenUiCardSpec,
    state: GenUiCardState,
): GenUiEvaluatedBindings {
    val values = cloneSafeState(state.values)
    val valueKeyByNodeId = LinkedHashMap<String, String>()
    val hiddenNodeIds = LinkedHashSet<String>()
    val disabledNodeIds = LinkedHashSet<String>()
    val textOverrides = LinkedHashMap<String, String>()

    // Pass 1: value defaults & node -> key map
    for (binding in spec.bindings) {
        if (binding is GenUiStateBinding.Value) {
            valueKeyByNodeId[binding.nodeId] = binding.stateKey
            if (binding.defaultValue != null &&
                isValidGenUiIdentifier(binding.stateKey) &&
                ownStateValue(values, binding.stateKey) == null
            ) {
                values[binding.stateKey] = cloneStateValue(binding.defaultValue)
            }
        }
    }

    // Pass 2: single-pass computed derivations (cycle-free by construction)
    for (binding in spec.bindings) {
        if (binding is GenUiStateBinding.Computed && isValidGenUiIdentifier(binding.targetKey)) {
            val sources = binding.sourceKeys.map { key -> ownStateValue(values, key) }
            values[binding.targetKey] = evalComputed(binding.op, sources, binding.separator)
        }
    }

    // Pass 3: visibility, disabled, and plain-text template overrides
    for (binding in spec.bindings) {
        when (binding) {
            is GenUiStateBinding.Visibility -> {
                val visible = evalCondition(binding.op, ownStateValue(values, binding.stateKey), binding.compareTo)
                if (!visible) hiddenNodeIds.add(binding.nodeId)
            }
            is GenUiStateBinding.Disabled -> {
                val disabled = evalCondition(binding.op, ownStateValue(values, binding.stateKey), binding.compareTo)
                if (disabled) disabledNodeIds.add(binding.nodeId)
            }
            is GenUiStateBinding.TextTemplate -> {
                textOverrides[binding.nodeId] = interpolateGenUiTemplate(binding.template, values)
            }
            is GenUiStateBinding.Value, is GenUiStateBinding.Computed -> Unit
        }
    }

    return GenUiEvaluatedBindings(
        values = values,
        hiddenNodeIds = hiddenNodeIds,
        disabledNodeIds = disabledNodeIds,
        textOverrides = textOverrides,
        valueKeyByNodeId = valueKeyByNodeId,
    )
}

/** Resolves a named typed intent safely against the current evaluated card state (`runtime.ts:235-285`). */
fun resolveGenUiIntent(
    intentId: String,
    spec: GenUiCardSpec,
    state: GenUiCardState,
): GenUiResolvedIntent? {
    if (!isValidGenUiIdentifier(intentId)) return null
    val intent = spec.intents[intentId] ?: return null
    val evaluated = evaluateGenUiBindings(spec, state)

    return when (intent) {
        is GenUiIntent.SendPrompt -> GenUiResolvedIntent.SendPrompt(
            text = interpolateGenUiTemplate(intent.promptTemplate, evaluated.values),
        )
        is GenUiIntent.SubmitForm -> {
            val payload = LinkedHashMap<String, GenUiStateValue>()
            val lines = ArrayList<String>()
            if (!intent.title.isNullOrEmpty()) {
                lines.add(intent.title)
            }
            for (field in intent.fields) {
                if (!isValidGenUiIdentifier(field)) continue
                val value = ownStateValue(evaluated.values, field) ?: GenUiStateValue.Null
                payload[field] = cloneStateValue(value)
                lines.add("- $field: ${formatStateScalar(value)}")
            }
            GenUiResolvedIntent.SubmitForm(
                title = intent.title,
                payload = payload,
                summaryText = lines.joinToString("\n"),
            )
        }
        is GenUiIntent.SetState -> GenUiResolvedIntent.SetState(
            stateKey = intent.stateKey,
            value = cloneStateValue(intent.value),
        )
        GenUiIntent.ResetState -> GenUiResolvedIntent.ResetState
        is GenUiIntent.CopyText -> GenUiResolvedIntent.CopyText(
            text = interpolateGenUiTemplate(intent.textTemplate, evaluated.values),
        )
        is GenUiIntent.OpenFile -> {
            val relativePath = validateGenUiRelativePath(intent.relativePath)
            GenUiResolvedIntent.OpenFile(relativePath = relativePath, line = intent.line)
        }
        is GenUiIntent.RunCommandProposal -> GenUiResolvedIntent.RunCommandProposal(
            command = interpolateGenUiTemplate(intent.commandTemplate, evaluated.values),
            rationale = intent.rationale,
        )
        GenUiIntent.Dismiss -> GenUiResolvedIntent.Dismiss
    }
}
