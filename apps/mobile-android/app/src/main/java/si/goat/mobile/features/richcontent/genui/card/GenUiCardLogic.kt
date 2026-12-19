package si.goat.mobile.features.richcontent.genui.card

import kotlin.math.abs
import kotlin.math.round
import kotlin.math.truncate
import si.goat.mobile.features.richcontent.genui.GenUiCardSpec
import si.goat.mobile.features.richcontent.genui.GenUiIntent
import si.goat.mobile.features.richcontent.genui.GenUiNode
import si.goat.mobile.features.richcontent.genui.GenUiResolvedIntent
import si.goat.mobile.features.richcontent.genui.GenUiStateValue
import si.goat.mobile.features.richcontent.genui.GenUiValidationException
import si.goat.mobile.features.richcontent.genui.validateGenUiRelativePath

/**
 * Localized strings required by [GenUiCardSurface] and [GenUiNodeView].
 * Mirrors RN `apps/mobile/src/features/genui/types.ts:GenUiCardCopy`.
 */
data class GenUiCardCopy(
    val streamingLabel: String,
    val dismissedLabel: String,
    val restoreLabel: String,
    val dismissLabel: String,
    val copiedLabel: String,
    val copyLabel: String,
    val resetLabel: String,
    val expandLabel: String,
    val collapseLabel: String,
)

/** Closed set of the 8 declarative GenUI intent kinds (`GenUiIntent.ts`, `GenUiCardHost.tsx:73-86`). */
enum class GenUiIntentKind {
    SEND_PROMPT,
    SUBMIT_FORM,
    SET_STATE,
    RESET_STATE,
    COPY_TEXT,
    OPEN_FILE,
    RUN_COMMAND_PROPOSAL,
    DISMISS,
}

fun GenUiIntent.intentKind(): GenUiIntentKind = when (this) {
    is GenUiIntent.SendPrompt -> GenUiIntentKind.SEND_PROMPT
    is GenUiIntent.SubmitForm -> GenUiIntentKind.SUBMIT_FORM
    is GenUiIntent.SetState -> GenUiIntentKind.SET_STATE
    GenUiIntent.ResetState -> GenUiIntentKind.RESET_STATE
    is GenUiIntent.CopyText -> GenUiIntentKind.COPY_TEXT
    is GenUiIntent.OpenFile -> GenUiIntentKind.OPEN_FILE
    is GenUiIntent.RunCommandProposal -> GenUiIntentKind.RUN_COMMAND_PROPOSAL
    GenUiIntent.Dismiss -> GenUiIntentKind.DISMISS
}

fun GenUiResolvedIntent.intentKind(): GenUiIntentKind = when (this) {
    is GenUiResolvedIntent.SendPrompt -> GenUiIntentKind.SEND_PROMPT
    is GenUiResolvedIntent.SubmitForm -> GenUiIntentKind.SUBMIT_FORM
    is GenUiResolvedIntent.SetState -> GenUiIntentKind.SET_STATE
    GenUiResolvedIntent.ResetState -> GenUiIntentKind.RESET_STATE
    is GenUiResolvedIntent.CopyText -> GenUiIntentKind.COPY_TEXT
    is GenUiResolvedIntent.OpenFile -> GenUiIntentKind.OPEN_FILE
    is GenUiResolvedIntent.RunCommandProposal -> GenUiIntentKind.RUN_COMMAND_PROPOSAL
    GenUiResolvedIntent.Dismiss -> GenUiIntentKind.DISMISS
}

/** True for the 4 intents the card carries out locally without any host handler (`GenUiCardSurface.tsx:31-36`). */
fun GenUiIntentKind.isCardLocal(): Boolean = when (this) {
    GenUiIntentKind.SET_STATE,
    GenUiIntentKind.RESET_STATE,
    GenUiIntentKind.DISMISS,
    GenUiIntentKind.COPY_TEXT,
    -> true
    GenUiIntentKind.SEND_PROMPT,
    GenUiIntentKind.SUBMIT_FORM,
    GenUiIntentKind.OPEN_FILE,
    GenUiIntentKind.RUN_COMMAND_PROPOSAL,
    -> false
}

/**
 * Responsive grid column clamp: caps to 2 columns below 380dp window width and 4 otherwise.
 * Mirrors RN `GenUiNodeView.tsx:86-88` (`genUiGridColumns`).
 */
fun genUiGridColumns(requested: Int, windowWidthDp: Int): Int {
    val cap = if (windowWidthDp < 380) 2 else 4
    return minOf(cap, requested).coerceAtLeast(1)
}

/**
 * Finite `Float` range and current value for Compose `ProgressBarRangeInfo` semantics.
 * When `min`/`max` overflow `Float` (for example `-1e308..1e308`) or collapse to equal `Float`s,
 * [isNormalized] is `true` and the range falls back to `0f..1f` with [current] set to the
 * overflow-safe fill fraction.
 */
data class GenUiFloatRange(
    val current: Float,
    val start: Float,
    val end: Float,
    val isNormalized: Boolean,
)

private fun normalizeSignedZero(value: Double): Double = if (value == 0.0) 0.0 else value

/**
 * Finite slider value from state, falling back to [min] (or `0.0` if bounds are non-finite).
 * Mirrors RN `GenUiNodeView.tsx:661`.
 */
fun genUiSliderDisplayValue(raw: GenUiStateValue?, min: Double, max: Double): Double {
    val fromState = (raw as? GenUiStateValue.Number)?.value
    if (fromState != null && fromState.isFinite()) return normalizeSignedZero(fromState)
    if (min.isFinite()) return normalizeSignedZero(min)
    if (max.isFinite()) return normalizeSignedZero(max)
    return 0.0
}

/**
 * Overflow-safe slider fill fraction in `0f..1f` (never `NaN` or `Infinity`).
 * Scales by `0.5` whenever `max - min` overflows IEEE-754 `Double` (e.g. `min = -1e308`, `max = 1e308`).
 * Mirrors RN `GenUiNodeView.tsx:284` without `Infinity / Infinity = NaN`.
 */
fun genUiSliderFraction(value: Double, min: Double, max: Double): Float {
    if (!value.isFinite() || !min.isFinite() || !max.isFinite() || min >= max) return 0f
    if (value <= min) return 0f
    if (value >= max) return 1f
    val span = max - min
    val raw = if (span.isFinite() && span > 0.0) {
        (value - min) / span
    } else {
        val halfMin = min * 0.5
        val halfSpan = max * 0.5 - halfMin
        if (halfSpan.isFinite() && halfSpan > 0.0) {
            (value * 0.5 - halfMin) / halfSpan
        } else {
            0.0
        }
    }
    if (!raw.isFinite()) return 0f
    val asFloat = raw.toFloat()
    return if (asFloat.isFinite()) asFloat.coerceIn(0f, 1f) else 0f
}

/**
 * Overflow-safe stepped and clamped slider commit value in `[min, max]`, always finite.
 * Mirrors RN `GenUiNodeView.tsx:287-289`.
 */
fun genUiSliderStepValue(raw: Double, min: Double, max: Double, step: Double?): Double {
    if (!min.isFinite() || !max.isFinite()) return 0.0
    if (min >= max) return normalizeSignedZero(min)
    if (raw.isNaN() || raw <= min) return normalizeSignedZero(min)
    if (raw == Double.POSITIVE_INFINITY) return normalizeSignedZero(max)
    val effectiveStep = if (step != null && step.isFinite() && step > 0.0) step else 1.0
    val diff = raw - min
    val stepped = if (diff.isFinite()) {
        val steps = diff / effectiveStep
        if (!steps.isFinite()) {
            raw.coerceIn(min, max)
        } else {
            val rounded = round(steps)
            val offset = rounded * effectiveStep
            if (offset.isFinite()) {
                val candidate = min + offset
                if (candidate.isFinite()) candidate.coerceIn(min, max) else max
            } else {
                steppedHalfScaled(min = min, max = max, roundedSteps = rounded, effectiveStep = effectiveStep)
            }
        }
    } else {
        val halfMin = min * 0.5
        val halfDiff = raw * 0.5 - halfMin
        val halfStep = effectiveStep * 0.5
        if (halfStep == 0.0) {
            raw.coerceIn(min, max)
        } else {
            val steps = halfDiff / halfStep
            if (!steps.isFinite()) {
                raw.coerceIn(min, max)
            } else {
                steppedHalfScaled(min = min, max = max, roundedSteps = round(steps), effectiveStep = effectiveStep)
            }
        }
    }
    val safe = if (stepped.isFinite()) stepped.coerceIn(min, max) else min
    return normalizeSignedZero(safe)
}

private fun steppedHalfScaled(
    min: Double,
    max: Double,
    roundedSteps: Double,
    effectiveStep: Double,
): Double {
    val halfOffset = roundedSteps * (effectiveStep * 0.5)
    if (!halfOffset.isFinite()) return max
    val halfCandidate = min * 0.5 + halfOffset
    if (!halfCandidate.isFinite()) return if (halfCandidate > 0.0) max else min
    val candidate = halfCandidate * 2.0
    return if (candidate.isFinite()) candidate.coerceIn(min, max) else if (halfCandidate >= 0.0) max else min
}

/**
 * Overflow-safe committed value for a slider track tap at [fraction] in `0f..1f`.
 * Non-finite fractions map to `0f` ([min]). Mirrors RN `GenUiNodeView.tsx:325`.
 */
fun genUiSliderValueForFraction(
    fraction: Float,
    min: Double,
    max: Double,
    step: Double?,
): Double {
    if (!min.isFinite() || !max.isFinite()) return 0.0
    if (min >= max) return normalizeSignedZero(min)
    val clamped = if (fraction.isFinite()) fraction.toDouble().coerceIn(0.0, 1.0) else 0.0
    if (clamped <= 0.0) return genUiSliderStepValue(min, min, max, step)
    if (clamped >= 1.0) return genUiSliderStepValue(max, min, max, step)
    val span = max - min
    val raw = if (span.isFinite()) {
        min + clamped * span
    } else {
        val halfMin = min * 0.5
        val halfSpan = max * 0.5 - halfMin
        val halfTarget = halfMin + clamped * halfSpan
        val scaled = halfTarget * 2.0
        if (scaled.isFinite()) scaled else if (halfTarget >= 0.0) max else min
    }
    return genUiSliderStepValue(raw, min, max, step)
}

/**
 * Overflow-safe `-`/`+` button step commit for a slider (`deltaSteps` is `-1` or `+1`).
 * Never overflows to `Infinity`, loops, or returns a non-finite value.
 */
fun genUiSliderStepBy(
    current: Double,
    deltaSteps: Int,
    min: Double,
    max: Double,
    step: Double?,
): Double {
    if (!min.isFinite() || !max.isFinite()) return 0.0
    if (min >= max) return normalizeSignedZero(min)
    val base = if (current.isFinite()) current else min
    val effectiveStep = if (step != null && step.isFinite() && step > 0.0) step else 1.0
    val raw = when {
        deltaSteps == 0 -> base
        deltaSteps > 0 -> {
            val delta = deltaSteps.toDouble() * effectiveStep
            if (delta.isFinite()) base + delta else Double.POSITIVE_INFINITY
        }
        else -> {
            val delta = deltaSteps.toDouble() * effectiveStep
            if (delta.isFinite()) base + delta else Double.NEGATIVE_INFINITY
        }
    }
    return genUiSliderStepValue(raw, min, max, effectiveStep)
}

/**
 * Finite [GenUiFloatRange] for Compose `ProgressBarRangeInfo` on sliders and progress bars.
 */
fun genUiSafeProgressRange(value: Double, min: Double, max: Double): GenUiFloatRange {
    val fraction = genUiSliderFraction(value, min, max)
    if (min.isFinite() && max.isFinite() && min < max) {
        val minF = min.toFloat()
        val maxF = max.toFloat()
        if (minF.isFinite() && maxF.isFinite() && minF < maxF) {
            val curF = if (value.isFinite()) value.toFloat() else minF
            val safeCur = when {
                curF.isFinite() -> curF.coerceIn(minF, maxF)
                curF > 0f -> maxF
                else -> minF
            }
            return GenUiFloatRange(current = safeCur, start = minF, end = maxF, isNormalized = false)
        }
    }
    return GenUiFloatRange(current = fraction, start = 0f, end = 1f, isNormalized = true)
}

/**
 * Clamped integer percentage for a `progress` node (`GenUiNodeView.tsx:530-531`).
 * Clamps early before dividing so extreme `value` / tiny `max` pairs never overflow to `Infinity`.
 */
fun genUiProgressPercent(value: Double, max: Double?): Int {
    val effectiveMax = if (max != null && max.isFinite() && max > 0.0) max else 100.0
    if (!value.isFinite() || value <= 0.0) return 0
    if (value >= effectiveMax) return 100
    val raw = (value / effectiveMax) * 100.0
    return if (raw.isFinite()) round(raw).toInt().coerceIn(0, 100) else 0
}

/** Finite `0f..1f` bar fill fraction derived from [genUiProgressPercent]. */
fun genUiProgressFraction(percent: Int): Float = (percent.coerceIn(0, 100) / 100f).coerceIn(0f, 1f)

/**
 * Finite total width and per-column width (in dp) for a `table` node.
 * Guards against non-finite `availableWidthDp` (e.g. `Dp.Infinity` inside unbounded scroll parents)
 * and overflow in `columns * minColumnWidthDp`.
 */
fun genUiTableDimensionsDp(
    columnCount: Int,
    availableWidthDp: Float,
    minColumnWidthDp: Float = 112f,
): Pair<Float, Float> {
    val safeMinCol = if (minColumnWidthDp.isFinite() && minColumnWidthDp > 0f) minColumnWidthDp else 112f
    val safeCols = columnCount.coerceAtLeast(1)
    val minTableRaw = safeMinCol * safeCols.toFloat()
    val minTable = if (minTableRaw.isFinite() && minTableRaw > 0f) minTableRaw else safeMinCol
    val safeAvailable = if (availableWidthDp.isFinite() && availableWidthDp > 0f) availableWidthDp else minTable
    val total = maxOf(safeAvailable, minTable)
    val col = (total / safeCols.toFloat()).takeIf { it.isFinite() && it > 0f } ?: safeMinCol
    return total to col
}

/**
 * True for block-level nodes that call `Modifier.fillMaxWidth()` and must receive `Modifier.weight(1f)`
 * inside a non-wrapping horizontal `Row` so sibling blocks do not collapse to 0 width (`N17-203`).
 * Inline/compact nodes (`Button`, `Badge`, `Text`, `Spacer`) measure at their natural width.
 */
fun genUiNodeExpandsInRow(node: GenUiNode): Boolean = when (node) {
    is GenUiNode.Button,
    is GenUiNode.Badge,
    is GenUiNode.Text,
    is GenUiNode.Spacer,
    -> false
    is GenUiNode.Stack,
    is GenUiNode.Grid,
    is GenUiNode.Section,
    is GenUiNode.Divider,
    is GenUiNode.Tabs,
    is GenUiNode.Heading,
    is GenUiNode.Metric,
    is GenUiNode.KeyValue,
    is GenUiNode.Table,
    is GenUiNode.Code,
    is GenUiNode.Progress,
    is GenUiNode.Callout,
    is GenUiNode.ListNode,
    is GenUiNode.TextInput,
    is GenUiNode.Select,
    is GenUiNode.Toggle,
    is GenUiNode.Slider,
    is GenUiNode.RadioGroup,
    -> true
}

/**
 * Formats a finite number the way JavaScript `String(n)` does (dropping `.0` on whole numbers).
 */
fun formatGenUiNumber(value: Double): String {
    if (!value.isFinite()) return ""
    if (value == 0.0) return "0"
    if (value == truncate(value) && abs(value) <= 9_007_199_254_740_991.0) {
        return value.toLong().toString()
    }
    return value.toString()
}

/**
 * Returns the validated workspace-relative path, or null if unsafe (`GenUiCardHost.tsx:20-26`).
 */
fun genUiWorkspaceRelativePathOrNull(path: String): String? = try {
    validateGenUiRelativePath(path)
} catch (_: GenUiValidationException) {
    null
}

/**
 * Selects the `open_file` handler following RN's handler-only rule (`GenUiCardHost.tsx:53-60, 81-82`).
 * An explicit caller handler or a scope handler is always trusted (still subject to `canOperateHost`
 * and workspace-relative path re-validation); only the fallback [default] handler (navigating to
 * `GoatRoute.ThreadFile`) requires [fileContext] (`ThreadFile` registered + environment + thread).
 */
fun <T> selectGenUiOpenFileHandler(fileContext: Boolean, explicit: T?, fromScope: T?, default: () -> T): T? =
    explicit ?: fromScope ?: if (fileContext) default() else null

/**
 * Host capability gate for `GenUiCardHost` (`GenUiCardHost.tsx:73-86`).
 * Card-local intents are always enabled; host-facing intents require `canOperateHost` and a handler.
 */
fun genUiCanHandleIntentKind(
    kind: GenUiIntentKind,
    canOperateHost: Boolean,
    hasFollowUp: Boolean,
    hasComposerPrefill: Boolean,
    hasOpenFile: Boolean,
): Boolean = when (kind) {
    GenUiIntentKind.SEND_PROMPT,
    GenUiIntentKind.SUBMIT_FORM,
    -> canOperateHost && hasFollowUp
    GenUiIntentKind.RUN_COMMAND_PROPOSAL -> canOperateHost && hasComposerPrefill
    GenUiIntentKind.OPEN_FILE -> canOperateHost && hasOpenFile
    GenUiIntentKind.SET_STATE,
    GenUiIntentKind.RESET_STATE,
    GenUiIntentKind.COPY_TEXT,
    GenUiIntentKind.DISMISS,
    -> true
}

/**
 * Evaluates whether a button or input targeting [intentId] can fire (`GenUiCardSurface.tsx:133-140`).
 */
fun genUiCanTriggerIntent(
    spec: GenUiCardSpec,
    intentId: String,
    canHandleIntentKind: ((GenUiIntentKind) -> Boolean)?,
): Boolean {
    val intent = spec.intents[intentId] ?: return false
    val kind = intent.intentKind()
    if (kind.isCardLocal()) return true
    return canHandleIntentKind?.invoke(kind) ?: true
}

/** Streaming skeleton copy (`GenUiCardSurface.tsx:66`). */
fun genUiStreamingSkeletonText(title: String?, copy: GenUiCardCopy): String {
    val trimmed = title?.trim().orEmpty()
    return if (trimmed.isNotEmpty()) "$trimmed - ${copy.streamingLabel}" else copy.streamingLabel
}

/** Dismissed bar title (`GenUiCardSurface.tsx:81`). */
fun genUiDismissedText(specTitle: String?, fenceTitle: String?, copy: GenUiCardCopy): String =
    specTitle?.takeIf { it.isNotEmpty() }
        ?: fenceTitle?.trim()?.takeIf { it.isNotEmpty() }
        ?: copy.dismissedLabel

/** Card header title (`GenUiCardSurface.tsx:142`). */
fun genUiHeaderTitle(specTitle: String?, fenceTitle: String?): String? =
    specTitle?.takeIf { it.isNotEmpty() } ?: fenceTitle?.trim()?.takeIf { it.isNotEmpty() }

/** Display string for a `text_input` bound state value (`GenUiNodeView.tsx:601`). */
fun genUiTextInputDisplayValue(value: GenUiStateValue?): String = when (value) {
    is GenUiStateValue.Str -> value.value
    is GenUiStateValue.Number -> formatGenUiNumber(value.value)
    else -> ""
}

/** Combined button disabled rule (`GenUiNodeView.tsx:581-582`). */
fun genUiButtonDisabled(
    interactive: Boolean,
    evaluatedDisabled: Boolean,
    nodeDisabled: Boolean?,
    canTrigger: Boolean,
): Boolean = !interactive || evaluatedDisabled || nodeDisabled == true || !canTrigger

/** Single-line IME submit guard for `text_input` (`GenUiNodeView.tsx:611-619`). */
fun genUiShouldSubmitTextInput(
    multiline: Boolean?,
    submitIntentId: String?,
    disabled: Boolean,
    canTrigger: Boolean,
): Boolean = multiline != true && !submitIntentId.isNullOrEmpty() && !disabled && canTrigger
