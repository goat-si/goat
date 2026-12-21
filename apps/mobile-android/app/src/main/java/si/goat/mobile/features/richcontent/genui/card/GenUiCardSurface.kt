package si.goat.mobile.features.richcontent.genui.card

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.richcontent.genui.GenUiCardSpec
import si.goat.mobile.features.richcontent.genui.GenUiCardState
import si.goat.mobile.features.richcontent.genui.GenUiParseResult
import si.goat.mobile.features.richcontent.genui.GenUiResolvedIntent
import si.goat.mobile.features.richcontent.genui.GenUiStateAction
import si.goat.mobile.features.richcontent.genui.GenUiStateValue
import si.goat.mobile.features.richcontent.genui.GenUiValidationException
import si.goat.mobile.features.richcontent.genui.createGenUiCardState
import si.goat.mobile.features.richcontent.genui.evaluateGenUiBindings
import si.goat.mobile.features.richcontent.genui.parseGenUiCard
import si.goat.mobile.features.richcontent.genui.reduceGenUiCardState
import si.goat.mobile.features.richcontent.genui.resolveGenUiIntent
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private class GenUiLastValidHolder {
    var code: String? = null
    var spec: GenUiCardSpec? = null
}

/**
 * Pure Compose rendering surface for a declarative GenUI Interactive Card (zero WebView).
 *
 * Implements RN `apps/mobile/src/features/genui/GenUiCardSurface.tsx`'s exact lifecycle:
 * - Streaming (`isFinal == false`) before the first valid parse: skeleton card (`"<title> - Preparing"` or `"Preparing"`, min height 48dp).
 * - Streaming after a valid parse: holds the last valid card in non-interactive preview mode (`interactive == false`).
 * - Final invalid payload (`isFinal == true`): discards any streaming preview and renders [fallback].
 * - Active card: optional header (title, subtitle, Dismiss when `dismissible`), recursive 22-node tree,
 *   and polite live-region footer feedback (`"Copied"` / `"Reset"`).
 * - Local state and feedback reset whenever `activeSpec.cardId` changes.
 */
@Composable
fun GenUiCardSurface(
    code: String,
    isFinal: Boolean,
    copy: GenUiCardCopy,
    modifier: Modifier = Modifier,
    title: String? = null,
    onIntent: ((GenUiResolvedIntent) -> Boolean)? = null,
    canHandleIntentKind: ((GenUiIntentKind) -> Boolean)? = null,
    fallback: (@Composable () -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val parsed = remember(code, isFinal) { parseGenUiCard(code, streaming = !isFinal) }
    val lastValidHolder = remember { GenUiLastValidHolder() }
    var stateSlot by remember { mutableStateOf<Pair<String, GenUiCardState>?>(null) }
    var feedbackSlot by remember { mutableStateOf<Pair<String, String>?>(null) }

    when (parsed) {
        is GenUiParseResult.Ok -> {
            if (lastValidHolder.code != code) {
                lastValidHolder.code = code
                lastValidHolder.spec = parsed.spec
            }
        }
        is GenUiParseResult.Failure -> {
            if (isFinal && lastValidHolder.spec != null) {
                // A settled invalid payload must never resurrect the streaming preview.
                lastValidHolder.code = null
                lastValidHolder.spec = null
            }
        }
    }

    val activeSpec: GenUiCardSpec? = when (parsed) {
        is GenUiParseResult.Ok -> parsed.spec
        is GenUiParseResult.Failure -> if (!isFinal) lastValidHolder.spec else null
    }

    if (activeSpec == null) {
        if (isFinal) {
            fallback?.invoke()
            return
        }
        Surface(
            modifier = modifier
                .fillMaxWidth()
                .padding(vertical = 4.dp)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag("genui-card-skeleton")
                .semantics(mergeDescendants = true) {},
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(12.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    text = genUiStreamingSkeletonText(title, copy),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        return
    }

    val cardState = if (stateSlot?.first == activeSpec.cardId) {
        stateSlot!!.second
    } else {
        createGenUiCardState(activeSpec)
    }
    val feedback = feedbackSlot?.takeIf { it.first == activeSpec.cardId }?.second
    val updateState: (GenUiCardState) -> Unit = { next ->
        stateSlot = activeSpec.cardId to next
    }
    val setFeedback: (String) -> Unit = { text ->
        feedbackSlot = activeSpec.cardId to text
    }

    val evaluated = remember(activeSpec, cardState) { evaluateGenUiBindings(activeSpec, cardState) }
    val interactive = isFinal

    if (cardState.dismissed) {
        Surface(
            modifier = modifier
                .fillMaxWidth()
                .padding(vertical = 4.dp)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .testTag("genui-card-dismissed"),
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = genUiDismissedText(activeSpec.title, title, copy),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                )
                Box(
                    modifier = Modifier
                        .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                        .clip(RoundedCornerShape(12.dp))
                        .testTag("genui-card-restore")
                        .clickable(
                            enabled = interactive,
                            role = Role.Button,
                            onClickLabel = copy.restoreLabel,
                            onClick = { updateState(cardState.copy(dismissed = false)) },
                        )
                        .semantics {
                            if (!interactive) disabled()
                        }
                        .padding(horizontal = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = copy.restoreLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                    )
                }
            }
        }
        return
    }

    val handleStateChange: (String, GenUiStateValue) -> Unit = { key, value ->
        if (interactive) {
            updateState(reduceGenUiCardState(activeSpec, cardState, GenUiStateAction.Set(key, value)))
        }
    }

    val handleCopyInline: (String) -> Unit = { text ->
        if (interactive) {
            val handled = onIntent?.invoke(GenUiResolvedIntent.CopyText(text)) ?: true
            if (handled) setFeedback(copy.copiedLabel)
        }
    }

    val handleTriggerIntent: (String) -> Unit = { intentId ->
        if (interactive) {
            val resolved = try {
                resolveGenUiIntent(intentId, activeSpec, cardState)
            } catch (_: GenUiValidationException) {
                null
            }
            when (resolved) {
                null -> Unit
                is GenUiResolvedIntent.SetState -> {
                    updateState(
                        reduceGenUiCardState(
                            activeSpec,
                            cardState,
                            GenUiStateAction.Set(resolved.stateKey, resolved.value),
                        ),
                    )
                }
                GenUiResolvedIntent.ResetState -> {
                    updateState(reduceGenUiCardState(activeSpec, cardState, GenUiStateAction.Reset))
                    setFeedback(copy.resetLabel)
                }
                GenUiResolvedIntent.Dismiss -> {
                    updateState(reduceGenUiCardState(activeSpec, cardState, GenUiStateAction.Dismiss))
                }
                else -> {
                    val handled = onIntent?.invoke(resolved) ?: true
                    if (resolved is GenUiResolvedIntent.CopyText && handled) {
                        setFeedback(copy.copiedLabel)
                    }
                }
            }
        }
    }

    val canTriggerIntent: (String) -> Boolean = { intentId ->
        genUiCanTriggerIntent(activeSpec, intentId, canHandleIntentKind)
    }

    val headingTitle = genUiHeaderTitle(activeSpec.title, title)
    val subtitle = activeSpec.subtitle?.takeIf { it.isNotEmpty() }
    val showHeader = headingTitle != null || subtitle != null || activeSpec.dismissible == true

    Surface(
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp)
            .testTag("genui-card-${activeSpec.cardId}"),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (showHeader) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.Top,
                ) {
                    Column(
                        modifier = Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        if (headingTitle != null) {
                            Text(
                                text = headingTitle,
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foreground,
                                modifier = Modifier.semantics { heading() },
                            )
                        }
                        if (subtitle != null) {
                            Text(
                                text = subtitle,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    if (activeSpec.dismissible == true) {
                        Box(
                            modifier = Modifier
                                .sizeIn(minWidth = GoatTokens.MinTouchTarget, minHeight = GoatTokens.MinTouchTarget)
                                .clip(RoundedCornerShape(12.dp))
                                .testTag("genui-card-dismiss")
                                .clickable(
                                    enabled = interactive,
                                    role = Role.Button,
                                    onClickLabel = copy.dismissLabel,
                                    onClick = {
                                        updateState(
                                            reduceGenUiCardState(activeSpec, cardState, GenUiStateAction.Dismiss),
                                        )
                                    },
                                )
                                .semantics {
                                    contentDescription = copy.dismissLabel
                                    if (!interactive) disabled()
                                }
                                .padding(horizontal = 8.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = copy.dismissLabel,
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }

            GenUiNodeView(
                node = activeSpec.root,
                evaluated = evaluated,
                interactive = interactive,
                copy = copy,
                onStateChange = handleStateChange,
                onTriggerIntent = handleTriggerIntent,
                onCopyInline = handleCopyInline,
                canTriggerIntent = canTriggerIntent,
            )

            if (feedback != null) {
                Text(
                    text = feedback,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier
                        .testTag("genui-card-feedback")
                        .semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }
}
