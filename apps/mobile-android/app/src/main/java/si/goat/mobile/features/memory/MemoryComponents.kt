package si.goat.mobile.features.memory

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Rule
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.History
import androidx.compose.material.icons.rounded.Inbox
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Lightbulb
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal fun MemoryEntryKind.iconVector(): ImageVector = when (this) {
    MemoryEntryKind.FACT -> Icons.Rounded.Lightbulb
    MemoryEntryKind.RULE -> Icons.AutoMirrored.Rounded.Rule
    MemoryEntryKind.PREFERENCE -> Icons.Rounded.Tune
    MemoryEntryKind.EPISODE -> Icons.Rounded.History
}

@Composable
private fun MemoryPrimaryButton(label: String, enabled: Boolean = true, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(12.dp),
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.primary,
            contentColor = colors.onPrimary,
            disabledContainerColor = colors.groupedCard,
            disabledContentColor = colors.foregroundTertiary,
        ),
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) { Text(label) }
}

@Composable
private fun MemorySecondaryButton(
    label: String,
    icon: ImageVector? = null,
    isDestructive: Boolean = false,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val tint = when {
        !enabled -> colors.foregroundTertiary
        isDestructive -> colors.danger
        else -> colors.foreground
    }
    val borderColor = when {
        !enabled -> colors.border
        isDestructive -> colors.dangerBorder
        else -> colors.border
    }
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(GoatTokens.BorderWidth, borderColor),
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(16.dp))
            Spacer(modifier = Modifier.width(6.dp))
        }
        Text(label, color = tint)
    }
}

@Composable
private fun memoryFieldColors() = OutlinedTextFieldDefaults.colors(
    focusedBorderColor = GoatTheme.colors.focus,
    unfocusedBorderColor = GoatTheme.colors.border,
    focusedContainerColor = GoatTheme.colors.groupedCard,
    unfocusedContainerColor = GoatTheme.colors.groupedCard,
    focusedTextColor = GoatTheme.colors.foreground,
    unfocusedTextColor = GoatTheme.colors.foreground,
)

/** Fixed 52dp header for the Memory v2 surface with borderless monochrome actions. */
@Composable
fun MemoryHeaderBar(
    entryCount: Int,
    onBack: (() -> Unit)? = null,
    onRefresh: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .height(GoatTokens.HeaderRowHeight)
            .background(colors.screen)
            .padding(horizontal = GoatTokens.HeaderEdgePadding),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (onBack != null) {
            IconButton(onClick = onBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.ChevronLeft, contentDescription = "Back", tint = colors.foreground)
            }
        }
        Text("Memory", style = MaterialTheme.typography.titleLarge, color = colors.foreground, maxLines = 1)
        Text(
            text = entryCount.toString(),
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundMuted,
        )
        Spacer(modifier = Modifier.weight(1f))
        IconButton(onClick = onRefresh, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(
                imageVector = Icons.Rounded.Refresh,
                contentDescription = "Refresh memory",
                tint = colors.foreground,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/**
 * Primary neutral-ink `Shared` vs `Bot` bucket switcher (`PHIL-05`: one primary control per surface).
 * Secondary Bot selection lives in the unified dropdown bar below.
 */
@Composable
fun MemoryBucketSegmentedControl(
    selectedTab: MemoryBucketTab,
    knownBotIds: List<String>,
    selectedBotId: String?,
    onSelectTab: (MemoryBucketTab) -> Unit,
    onSelectBot: (String?) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    // Retain signature parameters for backward compatibility; bot selection is unified in MemoryFilterDropdownBar.
    @Suppress("UNUSED_EXPRESSION")
    knownBotIds
    @Suppress("UNUSED_EXPRESSION")
    selectedBotId
    @Suppress("UNUSED_EXPRESSION")
    onSelectBot

    Surface(
        shape = CircleShape,
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(modifier = Modifier.fillMaxWidth().padding(4.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            MemoryBucketTab.entries.forEach { tab ->
                val isSelected = selectedTab == tab
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clip(CircleShape)
                        .background(if (isSelected) colors.primary else Color.Transparent)
                        .semantics { this.selected = isSelected }
                        .clickable(role = Role.Tab) { onSelectTab(tab) },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = tab.displayTitle,
                        style = MaterialTheme.typography.labelLarge,
                        color = if (isSelected) colors.onPrimary else colors.foreground,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/**
 * Unified secondary filter bar (`PHIL-05`: one secondary control grammar — monochrome `▾` dropdowns;
 * `PHIL-02`: quiet resting styling at default, monochrome ink fill when deviated from default).
 */
@Composable
fun MemoryFilterDropdownBar(
    selectedTab: MemoryBucketTab,
    knownBotIds: List<String>,
    selectedBotId: String?,
    selectedScope: MemoryScope,
    selectedKind: MemoryEntryKind?,
    onSelectBot: (String?) -> Unit,
    onSelectScope: (MemoryScope) -> Unit,
    onSelectKind: (MemoryEntryKind?) -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (selectedTab == MemoryBucketTab.BOT && knownBotIds.isNotEmpty()) {
            MemoryDropdownControl(
                label = selectedBotId ?: "All Bots",
                isActive = selectedBotId != null,
                accessibilityPrefix = "Filter by bot",
                options = listOf(null to "All Bots") + knownBotIds.map { it to it },
                selectedValue = selectedBotId,
                onSelect = onSelectBot,
            )
        }

        MemoryDropdownControl(
            label = selectedScope.displayTitle,
            isActive = selectedScope != MemoryScope.ALL,
            accessibilityPrefix = "Filter by scope",
            options = MemoryScope.entries.map { it to it.displayTitle },
            selectedValue = selectedScope,
            onSelect = onSelectScope,
        )

        MemoryDropdownControl(
            label = selectedKind?.displayTitle ?: "All Types",
            isActive = selectedKind != null,
            accessibilityPrefix = "Filter by entry type",
            options = listOf<Pair<MemoryEntryKind?, String>>(null to "All Types") +
                MemoryEntryKind.entries.map { it to it.displayTitle },
            selectedValue = selectedKind,
            onSelect = onSelectKind,
        )
    }
}

@Composable
private fun <T> MemoryDropdownControl(
    label: String,
    isActive: Boolean,
    accessibilityPrefix: String,
    options: List<Pair<T, String>>,
    selectedValue: T,
    onSelect: (T) -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }

    Box {
        Surface(
            onClick = { expanded = true },
            shape = RoundedCornerShape(12.dp),
            color = if (isActive) colors.primary else colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, if (isActive) colors.primary else colors.border),
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics { contentDescription = "$accessibilityPrefix: $label" },
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = if (isActive) colors.onPrimary else colors.foreground,
                    maxLines = 1,
                )
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = if (isActive) colors.onPrimary else colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }

        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            containerColor = colors.card,
        ) {
            options.forEach { (value, optionLabel) ->
                val isSelected = value == selectedValue
                DropdownMenuItem(
                    text = {
                        Text(
                            text = optionLabel,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foreground,
                        )
                    },
                    trailingIcon = if (isSelected) {
                        {
                            Icon(
                                imageVector = Icons.Rounded.Check,
                                contentDescription = "Selected",
                                tint = colors.foreground,
                                modifier = Modifier.size(16.dp),
                            )
                        }
                    } else {
                        null
                    },
                    onClick = {
                        expanded = false
                        onSelect(value)
                    },
                )
            }
        }
    }
}

/** Prominent honest warning banner whenever the host reported an incomplete memory search scan. */
@Composable
fun MemoryIncompleteScanBanner(
    message: String,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.warning),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Rounded.Warning, null, tint = colors.warning, modifier = Modifier.padding(top = 2.dp).size(18.dp))
                Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text("Incomplete memory search", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    Text(message, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
            }
            MemorySecondaryButton("Retry scan", icon = Icons.Rounded.Refresh, onClick = onRetry)
        }
    }
}

/** Flat card displaying one memory entry with revision, kind, scope, read-only guard, and Edit/Delete actions (`>= 12sp`). */
@Composable
fun MemoryEntryCardView(
    entry: MemoryEntry,
    pendingMutation: PendingMemoryMutation? = null,
    onEdit: () -> Unit,
    onDelete: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val hasActivePending = pendingMutation?.status?.isPending == true

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(entry.kind.iconVector(), null, tint = colors.foregroundMuted, modifier = Modifier.size(15.dp))
                Text(entry.kind.displayTitle, style = MaterialTheme.typography.labelMedium, color = colors.foreground)
                Text("·", style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                Text(entry.scope.displayTitle, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                Spacer(modifier = Modifier.weight(1f))
                if (entry.readOnly) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(3.dp),
                    ) {
                        Icon(Icons.Rounded.Lock, "Read-only", tint = colors.foregroundMuted, modifier = Modifier.size(12.dp))
                        Text("Read-only", style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                    }
                }
                Text(
                    text = entry.revision,
                    style = GoatTokens.TabularNumericStyle.copy(fontFamily = FontFamily.Monospace),
                    color = colors.foregroundMuted,
                )
            }
            Text(entry.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(entry.content, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            if (entry.tags.isNotEmpty()) {
                Row(
                    modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    entry.tags.take(5).forEach { tag ->
                        Text(
                            text = "#$tag",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            pendingMutation?.let { MemoryMutationStatusLabel(it) }
            if (!entry.readOnly) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    MemorySecondaryButton("Edit", icon = Icons.Rounded.Edit, enabled = !hasActivePending, onClick = onEdit)
                    MemorySecondaryButton("Delete", icon = Icons.Rounded.DeleteOutline, isDestructive = true, enabled = !hasActivePending, onClick = onDelete)
                }
            }
        }
    }
}

@Composable
private fun MemoryMutationStatusLabel(mutation: PendingMemoryMutation) {
    val colors = GoatTheme.colors
    when (val status = mutation.status) {
        MemoryMutationStatus.Queued, MemoryMutationStatus.InFlight -> Text(
            text = if (mutation.kind is MemoryMutationKind.Delete) "Pending delete" else "Pending edit",
            style = MaterialTheme.typography.labelMedium,
            color = colors.warning,
        )
        is MemoryMutationStatus.Conflict -> Text(
            text = "Revision conflict (remote ${status.actualRevision})",
            style = GoatTokens.TabularNumericStyle,
            color = colors.danger,
        )
        is MemoryMutationStatus.Failed -> Text(
            text = "Failed: ${status.reason}",
            style = MaterialTheme.typography.labelMedium,
            color = colors.danger,
        )
        MemoryMutationStatus.Committed, MemoryMutationStatus.Cancelled -> Unit
    }
}

/** Strip surfacing queued and conflicted memory mutations with Flush and per-item Cancel controls. */
@Composable
fun MemoryPendingQueueStrip(
    pendingMutations: List<PendingMemoryMutation>,
    conflictedMutations: List<PendingMemoryMutation>,
    isFlushing: Boolean,
    onFlush: () -> Unit,
    onCancel: (String) -> Unit,
    onDismissConflict: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Rounded.Inbox, null, tint = colors.warning, modifier = Modifier.size(18.dp))
                Text(
                    text = "Pending queue (${pendingMutations.size})",
                    style = MaterialTheme.typography.titleMedium.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                if (pendingMutations.isNotEmpty()) {
                    MemoryPrimaryButton(if (isFlushing) "Syncing..." else "Flush queue", !isFlushing, onFlush)
                }
            }
            pendingMutations.forEach { mutation ->
                val summary = when (val kind = mutation.kind) {
                    is MemoryMutationKind.Edit -> "Edit ${kind.title.ifEmpty { mutation.entryId }} (${mutation.expectedRevision})"
                    is MemoryMutationKind.Delete -> "Delete ${mutation.entryId} (${mutation.expectedRevision})"
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(summary, style = MaterialTheme.typography.bodySmall, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    MemorySecondaryButton("Undo", enabled = !isFlushing) { onCancel(mutation.mutationId) }
                }
            }
            conflictedMutations.forEach { mutation ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "Conflict on ${mutation.entryId} (${mutation.expectedRevision})",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    MemorySecondaryButton("Dismiss") { onDismissConflict(mutation.mutationId) }
                }
            }
        }
    }
}

/** Modal sheet for editing a writable memory entry before adding it to the mutation queue. */
@Composable
fun MemoryEditSheetView(
    draft: MemoryEditDraftState,
    onCancel: () -> Unit,
    onSubmit: () -> Unit,
    onTitleChange: (String) -> Unit,
    onContentChange: (String) -> Unit,
    onTagsTextChange: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val fieldColors = memoryFieldColors()
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            MemorySecondaryButton("Cancel", enabled = !draft.isSubmitting, onClick = onCancel)
            Text("Edit memory", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            MemoryPrimaryButton(if (draft.isSubmitting) "Queueing..." else "Queue Edit", !draft.isSubmitting, onSubmit)
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)
        Column(
            modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(GoatTokens.HeaderEdgePadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Revision guard: ${draft.expectedRevision} · ${draft.bucket.displayTitle} · ${draft.scope.displayTitle}",
                style = GoatTokens.TabularNumericStyle.copy(fontFamily = FontFamily.Monospace),
                color = colors.foregroundMuted,
            )
            draft.validationError?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
            val editable = !draft.isSubmitting
            OutlinedTextField(
                value = draft.title,
                onValueChange = onTitleChange,
                enabled = editable,
                placeholder = { Text("Title", color = colors.foregroundTertiary) },
                singleLine = true,
                textStyle = MaterialTheme.typography.titleMedium,
                shape = RoundedCornerShape(12.dp),
                colors = fieldColors,
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            )
            OutlinedTextField(
                value = draft.content,
                onValueChange = onContentChange,
                enabled = editable,
                placeholder = { Text("Memory content", color = colors.foregroundTertiary) },
                textStyle = MaterialTheme.typography.bodyMedium,
                shape = RoundedCornerShape(12.dp),
                colors = fieldColors,
                modifier = Modifier.fillMaxWidth().heightIn(min = 160.dp),
            )
            OutlinedTextField(
                value = draft.tagsText,
                onValueChange = onTagsTextChange,
                enabled = editable,
                placeholder = { Text("Tags (comma separated)", color = colors.foregroundTertiary) },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyMedium,
                shape = RoundedCornerShape(12.dp),
                colors = fieldColors,
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            )
        }
    }
}

/** Floating Undo Toast bar with >= 48dp `Undo` and dismiss controls. */
@Composable
fun MemoryUndoToastView(
    toast: MemoryUndoToastState,
    onUndo: () -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = if (toast.isDelete) Icons.Rounded.DeleteOutline else Icons.Rounded.Edit,
                contentDescription = null,
                tint = if (toast.isDelete) colors.warning else colors.foreground,
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = toast.message,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foreground,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            MemoryPrimaryButton("Undo", onClick = onUndo)
            IconButton(onClick = onDismiss, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Close, "Dismiss undo toast", tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
            }
        }
    }
}
