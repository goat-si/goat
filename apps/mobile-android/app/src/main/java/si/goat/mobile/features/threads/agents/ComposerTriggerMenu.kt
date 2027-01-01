package si.goat.mobile.features.threads.agents

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AlternateEmail
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.Widgets
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.util.Locale

private val TRIGGER_MENU_RADIUS = 16.dp

/**
 * Monochrome composer trigger menu matching RN `ComposerCommandPopover.tsx`
 * (uppercase tracked section headers, optional dismiss button, leading monochrome icon, inline
 * title + muted description + trailing category prefix hint, and hairline dividers).
 * Section headers and rows follow the mobile mention menu in composerTriggerParity.ts:75-134.
 */
@Composable
fun ComposerTriggerMenu(
    sections: List<TriggerMenuSection>,
    emptyMessage: String?,
    onSelect: (TriggerMenuRow) -> Unit,
    modifier: Modifier = Modifier,
    onDismiss: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val rowRipple = ripple()
    val shape = RoundedCornerShape(TRIGGER_MENU_RADIUS)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(colors.card, shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .heightIn(max = 220.dp)
            .verticalScroll(rememberScrollState()),
    ) {
        if (sections.none { it.rows.isNotEmpty() }) {
            if (emptyMessage != null) {
                Text(
                    text = emptyMessage,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            return@Column
        }
        sections.forEachIndexed { sectionIndex, section ->
            if (section.rows.isEmpty()) return@forEachIndexed
            if (sectionIndex > 0) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(GoatTokens.BorderWidth)
                        .background(colors.divider),
                )
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 14.dp, end = if (sectionIndex == 0 && onDismiss != null) 4.dp else 14.dp, top = 8.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = composerMenuHeading(section.label).uppercase(Locale.ROOT),
                    color = colors.foregroundMuted,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = 0.06.em,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .weight(1f)
                        .semantics { heading() },
                )
                if (sectionIndex == 0 && onDismiss != null) {
                    Box(
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .clip(CircleShape)
                            .clickable(role = Role.Button, onClick = onDismiss)
                            .describedAs(stringResource(R.string.label_dismiss_suggestions)),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
            section.rows.forEachIndexed { rowIndex, row ->
                val description = row.description?.takeIf { it.isNotBlank() }
                val trailingHint = if (row.keepsMenuOpen && row.insertText.startsWith("@")) row.insertText else null
                Row(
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
                            contentDescription = if (description == null) row.title else row.title + ", " + description
                        }
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(
                        imageVector = triggerRowIcon(row),
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = row.title,
                        color = colors.foreground,
                        fontSize = 15.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                    )
                    if (description != null) {
                        Text(
                            text = description,
                            color = colors.foregroundMuted,
                            fontSize = 12.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                    } else {
                        Spacer(modifier = Modifier.weight(1f))
                    }
                    if (trailingHint != null) {
                        Text(
                            text = trailingHint,
                            color = colors.foregroundTertiary,
                            fontSize = 12.sp,
                            maxLines = 1,
                        )
                    }
                }
                if (rowIndex < section.rows.lastIndex) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(GoatTokens.BorderWidth)
                            .background(colors.divider),
                    )
                }
            }
        }
    }
}

private fun triggerRowIcon(row: TriggerMenuRow): ImageVector = when {
    row.title.startsWith("/") || row.id.startsWith("cmd:") || row.id.startsWith("pcmd:") -> Icons.Outlined.Terminal
    row.id == "capability:browser" || row.title.equals("Browser", ignoreCase = true) -> Icons.Outlined.Public
    row.id == "capability:phone" || row.title.equals("Phone", ignoreCase = true) -> Icons.Outlined.Smartphone
    row.id == "capability:computer" || row.id == "category:app" -> Icons.Outlined.Computer
    row.id == "category:skill" || row.insertText == "@skill:" -> Icons.Outlined.Widgets
    row.id == "category:file" || row.insertText == "@file:" -> Icons.Outlined.Folder
    row.id == "category:thread" || row.insertText == "@thread:" -> Icons.Outlined.ChatBubbleOutline
    else -> Icons.Outlined.AlternateEmail
}

/** apps/mobile/src/features/threads/use-composer-command-menu.ts:1082-1103. */
@Composable
fun ComposerTriggerMenu(viewModel: AgentAwarenessViewModel, modifier: Modifier = Modifier) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    ComposerTriggerMenu(state.sections, state.emptyMessage, viewModel::selectRow, modifier)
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
                Text(stringResource(R.string.action_ok), color = colors.foreground, fontSize = 14.sp)
            }
        },
    )
}
