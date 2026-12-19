package si.goat.mobile.features.richcontent.genui.card

import kotlin.math.abs
import kotlin.math.round
import kotlin.math.truncate
import si.goat.mobile.features.richcontent.genui.GenUiCardSpec
import si.goat.mobile.features.richcontent.genui.GenUiIntent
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
 * Stepped and clamped slider commit value.
 * Mirrors RN `GenUiNodeView.tsx:287-289`.
 */
fun genUiSliderStepValue(raw: Double, min: Double, max: Double, step: Double?): Double {
    val effectiveStep = if (step != null && step.isFinite() && step > 0.0) step else 1.0
    val stepped = min + round((raw - min) / effectiveStep) * effectiveStep
    return stepped.coerceIn(min, max)
}

/**
 * Clamped integer percentage for a `progress` node (`GenUiNodeView.tsx:530-531`).
 */
fun genUiProgressPercent(value: Double, max: Double?): Int {
    val effectiveMax = if (max != null && max.isFinite() && max > 0.0) max else 100.0
    if (!value.isFinite()) return 0
    return round((value / effectiveMax) * 100.0).toInt().coerceIn(0, 100)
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
 * The open_file handler, or null (button disabled). RN gets its handler only from screens that have a file
 * context (GenUiCardHost.tsx:53-56, 81-82; GoatBotMarkdown.tsx:140-151 gates on environment and thread). On
 * Android every open goes to the ThreadFile route, so a handler counts only with [fileContext]: ThreadFile
 * registered and a scope with environment and thread. Then the caller's handler wins, then the scope's, then
 * [default] (the ThreadFile navigation file links use).
 */
fun <T> selectGenUiOpenFileHandler(fileContext: Boolean, explicit: T?, fromScope: T?, default: () -> T): T? =
    if (!fileContext) null else explicit ?: fromScope ?: default()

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
