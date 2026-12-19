package si.goat.mobile.features.agentawareness

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** RN `ComposerCommandPopover` max scroll height (ComposerCommandPopover.tsx:399). */
internal val COMPOSER_TRIGGER_MENU_MAX_HEIGHT = 220.dp

private fun fallbackGroupLabel(triggerKind: ComposerTriggerKind?): String? = when (triggerKind) {
    ComposerTriggerKind.PULL_REQUEST -> "Pull requests"
    ComposerTriggerKind.SLASH_COMMAND -> "Commands"
    ComposerTriggerKind.SKILL -> "Skills"
    ComposerTriggerKind.PATH -> "Mentions"
    null -> null
}

/**
 * Monochrome composer trigger popover menu with 220dp height cap, "Dismiss suggestions" control,
 * and "Retry search" error row.
 *
 * RN truth:
 * - apps/mobile/src/features/threads/ComposerCommandPopover.tsx:190-203,335-343,361-489
 * - apps/mobile/src/features/threads/composerTriggerParity.ts:75-134
 */
@Composable
fun ComposerTriggerMenu(
    sections: List<TriggerMenuSection>,
    emptyMessage: String?,
    onSelect: (TriggerMenuRow) -> Unit,
    modifier: Modifier = Modifier,
    error: String? = null,
    triggerKind: ComposerTriggerKind? = null,
    isLoading: Boolean = false,
    onDismiss: (() -> Unit)? = null,
    onRetrySearch: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val rowRipple = ripple()
    val nonEmptySections = sections.filter { it.rows.isNotEmpty() }
    val hasRows = nonEmptySections.isNotEmpty()
    val fallbackHeader = if (!hasRows) fallbackGroupLabel(triggerKind) else null

    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(16.dp),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            if (!hasRows && (fallbackHeader != null || onDismiss != null)) {
                MenuSectionHeaderRow(
                    label = fallbackHeader,
                    onDismiss = onDismiss,
                )
            }
            if (hasRows) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = COMPOSER_TRIGGER_MENU_MAX_HEIGHT)
                        .verticalScroll(rememberScrollState()),
                ) {
                    if (error != null) {
                        MenuErrorRow(error = error, onRetrySearch = onRetrySearch)
                    }
                    nonEmptySections.forEachIndexed { sectionIndex, section ->
                        MenuSectionHeaderRow(
                            label = section.label,
                            onDismiss = if (sectionIndex == 0) onDismiss else null,
                        )
                        section.rows.forEach { row ->
                            val description = row.description?.takeIf { it.isNotBlank() }
                            Column(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 48.dp)
                                    .clickable(
                                        interactionSource = remember(row.id) { MutableInteractionSource() },
                                        indication = rowRipple,
                                        role = Role.Button,
                                        onClick = { onSelect(row) },
                                    )
                                    .semantics {
                                        contentDescription =
                                            if (description == null) row.title else row.title + ", " + description
                                    }
                                    .padding(horizontal = 16.dp, vertical = 8.dp),
                                verticalArrangement = Arrangement.Center,
                            ) {
                                if (row.title.startsWith("/skill:")) {
                                    Text(
                                        text = buildAnnotatedString {
                                            withStyle(SpanStyle(color = colors.foregroundMuted)) {
                                                append("/skill:")
                                            }
                                            append(row.title.removePrefix("/skill:"))
                                        },
                                        color = colors.foreground,
                                        fontSize = 14.sp,
                                        fontWeight = FontWeight.Medium,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                } else {
                                    Text(
                                        text = row.title,
                                        color = colors.foreground,
                                        fontSize = 14.sp,
                                        fontWeight = FontWeight.Medium,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                                if (description != null) {
                                    Text(
                                        text = description,
                                        color = colors.foregroundMuted,
                                        fontSize = 12.sp,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                        }
                    }
                    if (isLoading) {
                        Text(
                            text = "Loading more…",
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                            color = colors.foregroundTertiary,
                            fontSize = 12.sp,
                            maxLines = 1,
                        )
                    }
                }
            } else if (error != null || emptyMessage != null) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = error ?: emptyMessage.orEmpty(),
                        modifier = Modifier
                            .weight(1f)
                            .semantics {
                                if (error != null) liveRegion = LiveRegionMode.Polite
                            },
                        color = colors.foregroundMuted,
                        fontSize = 12.sp,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (error != null && onRetrySearch != null) {
                        RetrySearchButton(onRetrySearch = onRetrySearch)
                    }
                }
            }
        }
    }
}

@Composable
private fun MenuSectionHeaderRow(
    label: String?,
    onDismiss: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 4.dp, top = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (label != null) {
            Text(
                text = label,
                modifier = Modifier.padding(vertical = 8.dp),
                color = colors.foregroundMuted,
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Spacer(modifier = Modifier.weight(1f))
        if (onDismiss != null) {
            val interaction = remember { MutableInteractionSource() }
            Box(
                modifier = Modifier
                    .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                    .clickable(
                        interactionSource = interaction,
                        indication = ripple(),
                        role = Role.Button,
                        onClick = onDismiss,
                    )
                    .semantics { contentDescription = "Dismiss suggestions" },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.Close,
                    contentDescription = null,
                    modifier = Modifier.size(16.dp),
                    tint = colors.foregroundTertiary,
                )
            }
        }
    }
}

@Composable
private fun MenuErrorRow(
    error: String,
    onRetrySearch: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            text = error,
            modifier = Modifier
                .weight(1f)
                .semantics { liveRegion = LiveRegionMode.Polite },
            color = colors.foregroundTertiary,
            fontSize = 12.sp,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (onRetrySearch != null) {
            RetrySearchButton(onRetrySearch = onRetrySearch)
        }
    }
}

@Composable
private fun RetrySearchButton(onRetrySearch: () -> Unit) {
    val colors = GoatTheme.colors
    val interaction = remember { MutableInteractionSource() }
    Box(
        modifier = Modifier
            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
            .clickable(
                interactionSource = interaction,
                indication = ripple(),
                role = Role.Button,
                onClick = onRetrySearch,
            )
            .semantics { contentDescription = "Retry search" }
            .padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = "Retry",
            color = colors.foreground,
            fontSize = 12.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
        )
    }
}

/**
 * ViewModel-backed composer trigger popover (lane A3 mount hook).
 * RN truth: apps/mobile/src/features/threads/use-composer-command-menu.ts:1082-1103,
 * apps/mobile/src/features/threads/ComposerCommandPopover.tsx:231-237,361-489.
 */
@Composable
fun ComposerTriggerMenu(viewModel: AgentAwarenessViewModel, modifier: Modifier = Modifier) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    if (state.trigger != null) {
        ComposerTriggerMenu(
            sections = state.sections,
            emptyMessage = state.emptyMessage,
            onSelect = viewModel::selectRow,
            modifier = modifier,
            error = state.searchError,
            triggerKind = state.trigger?.kind,
            isLoading = state.isSearching,
            onDismiss = viewModel::dismissTrigger,
            onRetrySearch = viewModel::retrySearch,
        )
    }
    state.alert?.let { AgentAlertDialog(it, viewModel::dismissAlert) }
}

/** apps/mobile/src/components/ui/Dialog.android.tsx:81-83. */
@Composable
internal fun AgentAlertDialog(alert: AgentAlert, dismiss: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(alert.title, color = colors.foreground, fontSize = 16.sp) },
        text = alert.message?.let { message ->
            { Text(message, color = colors.foregroundMuted, fontSize = 14.sp) }
        },
        containerColor = colors.card,
        confirmButton = {
            TextButton(onClick = dismiss, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("OK", color = colors.foreground, fontSize = 14.sp)
            }
        },
    )
}
