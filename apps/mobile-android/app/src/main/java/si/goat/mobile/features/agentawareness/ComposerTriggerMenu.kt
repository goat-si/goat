package si.goat.mobile.features.agentawareness

import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Monochrome composer trigger menu.
 * Section headers and rows follow the mobile mention menu in composerTriggerParity.ts:75-134.
 */
@Composable
fun ComposerTriggerMenu(
    sections: List<TriggerMenuSection>,
    emptyMessage: String?,
    onSelect: (TriggerMenuRow) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val rowRipple = ripple()
    Column(
        modifier = modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState()),
    ) {
        if (sections.none { it.rows.isNotEmpty() }) {
            if (emptyMessage != null) {
                Text(
                    text = emptyMessage,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                    color = colors.foregroundMuted,
                    fontSize = 14.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            return@Column
        }
        sections.forEach { section ->
            if (section.rows.isEmpty()) return@forEach
            Text(
                text = section.label,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                color = colors.foregroundMuted,
                fontSize = 12.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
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
                            contentDescription = if (description == null) row.title else row.title + ", " + description
                        }
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.Center,
                ) {
                    Text(
                        text = row.title,
                        color = colors.foreground,
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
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
    }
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
                Text("OK", color = colors.foreground, fontSize = 14.sp)
            }
        },
    )
}
