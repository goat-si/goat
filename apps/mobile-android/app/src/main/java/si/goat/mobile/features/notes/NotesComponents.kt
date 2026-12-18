package si.goat.mobile.features.notes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Inventory2
import androidx.compose.material.icons.rounded.PushPin
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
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
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal fun NoteItemKind.iconVector(): ImageVector = when (this) {
    NoteItemKind.NOTE -> Icons.Rounded.Description
    NoteItemKind.ARTIFACT -> Icons.Rounded.Inventory2
}

@Composable
private fun NotesPrimaryButton(
    label: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(12.dp),
        colors = ButtonDefaults.buttonColors(containerColor = colors.primary, contentColor = colors.onPrimary),
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) { Text(label) }
}

@Composable
private fun NotesSecondaryButton(
    label: String,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) { Text(label, color = colors.foreground) }
}

@Composable
private fun notesFieldColors() = OutlinedTextFieldDefaults.colors(
    focusedBorderColor = GoatTheme.colors.focus,
    unfocusedBorderColor = GoatTheme.colors.border,
    focusedContainerColor = GoatTheme.colors.groupedCard,
    unfocusedContainerColor = GoatTheme.colors.groupedCard,
    focusedTextColor = GoatTheme.colors.foreground,
    unfocusedTextColor = GoatTheme.colors.foreground,
)

/** Fixed 52dp header for the Notes & Artifacts catalog surface. */
@Composable
fun NotesHeaderBar(
    noteCount: Int,
    onBack: (() -> Unit)? = null,
    onCreateNew: () -> Unit,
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
        Text("Notes", style = MaterialTheme.typography.titleLarge, color = colors.foreground, maxLines = 1)
        Surface(shape = CircleShape, color = colors.groupedCard) {
            Text(
                text = noteCount.toString(),
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            )
        }
        Spacer(modifier = Modifier.weight(1f))
        IconButton(onClick = onCreateNew, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Surface(
                shape = CircleShape,
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.size(36.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Add,
                    contentDescription = "New note",
                    tint = colors.foreground,
                    modifier = Modifier.padding(8.dp),
                )
            }
        }
    }
}

/** Flat neutral catalog card displaying note metadata, tags, pin state, and revision number. */
@Composable
fun NoteCatalogRowCard(
    note: NoteRecord,
    onSelect: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(role = Role.Button, onClick = onSelect),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(note.kind.iconVector(), null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
                Text(
                    text = note.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (note.pinned) {
                    Icon(Icons.Rounded.PushPin, "Pinned", tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
                }
                Surface(shape = CircleShape, color = colors.groupedCard) {
                    Text(
                        text = "v${note.version}",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 7.dp, vertical = 3.dp),
                    )
                }
            }
            if (note.body.isNotEmpty()) {
                Text(
                    text = note.body,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                GoatSemanticBadge(note.kind.displayTitle, colors.groupedCard, colors.foregroundMuted)
                note.tags.take(4).forEach { tag ->
                    GoatSemanticBadge("#$tag", colors.groupedCard, colors.foreground)
                }
            }
        }
    }
}

/**
 * Optimistic concurrency (`expected_version`) conflict banner with side-by-side Local vs Remote
 * summary and `Keep Local`, `Keep Remote`, and `Save as Copy` resolution actions.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NoteConflictBannerView(
    conflict: NoteConflict,
    isResolving: Boolean = false,
    onResolve: (NoteConflictResolution) -> Unit,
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
                Icon(
                    imageVector = Icons.Rounded.Warning,
                    contentDescription = null,
                    tint = colors.warning,
                    modifier = Modifier.padding(top = 2.dp).size(18.dp),
                )
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text("Revision conflict detected", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                    Text(
                        text = "Your draft is based on v${conflict.baseVersion}, while remote is now v${conflict.remoteVersion}.",
                        style = MaterialTheme.typography.bodySmall.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                        color = colors.foregroundMuted,
                    )
                }
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ConflictComparisonColumn(
                    heading = "Local Draft (v${conflict.baseVersion})",
                    title = conflict.localTitle,
                    body = conflict.localBody,
                    tags = conflict.localTags,
                    modifier = Modifier.weight(1f),
                )
                ConflictComparisonColumn(
                    heading = "Remote (v${conflict.remoteVersion})",
                    title = conflict.remoteTitle,
                    body = conflict.remoteBody,
                    tags = conflict.remoteTags,
                    modifier = Modifier.weight(1f),
                )
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                NotesPrimaryButton(NoteConflictResolution.KEEP_LOCAL.displayTitle, !isResolving) {
                    onResolve(NoteConflictResolution.KEEP_LOCAL)
                }
                NotesSecondaryButton(NoteConflictResolution.KEEP_REMOTE.displayTitle, !isResolving) {
                    onResolve(NoteConflictResolution.KEEP_REMOTE)
                }
                NotesSecondaryButton(NoteConflictResolution.SAVE_AS_COPY.displayTitle, !isResolving) {
                    onResolve(NoteConflictResolution.SAVE_AS_COPY)
                }
            }
        }
    }
}

@Composable
private fun ConflictComparisonColumn(
    heading: String,
    title: String,
    body: String,
    tags: List<String>,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(shape = RoundedCornerShape(10.dp), color = colors.groupedCard, modifier = modifier) {
        Column(modifier = Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(heading, style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted)
            Text(
                text = title.ifEmpty { "(Untitled)" },
                style = MaterialTheme.typography.labelLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = body.ifEmpty { "(Empty body)" },
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            if (tags.isNotEmpty()) {
                Text(
                    text = tags.joinToString(" ") { "#$it" },
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** Markdown editor draft pane/sheet with Write/Preview toggle, tag editor, conflict banner, and save/delete. */
@Composable
fun NoteEditorPaneView(
    editorState: NotesEditorSheetState,
    activeConflict: NoteConflict?,
    isResolvingConflict: Boolean,
    onClose: () -> Unit,
    onSave: () -> Unit,
    onDelete: () -> Unit,
    onModeChange: (NoteEditorMode) -> Unit,
    onKindChange: (NoteItemKind) -> Unit,
    onTitleChange: (String) -> Unit,
    onBodyChange: (String) -> Unit,
    onTagInputChange: (String) -> Unit,
    onAddTag: () -> Unit,
    onRemoveTag: (String) -> Unit,
    onResolveConflict: (NoteConflictResolution) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val fieldColors = notesFieldColors()

    Column(modifier = modifier.fillMaxSize().background(colors.screen)) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            NotesSecondaryButton("Close", onClick = onClose)
            Spacer(modifier = Modifier.weight(1f))
            if (!editorState.isNewNote) {
                Text(
                    text = "v${editorState.draft.baseVersion}${if (editorState.draft.dirty) " · Unsaved" else ""}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
                IconButton(onClick = onDelete, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.DeleteOutline, contentDescription = "Delete note", tint = colors.danger)
                }
            }
            NotesPrimaryButton(if (editorState.isSaving) "Saving..." else "Save", !editorState.isSaving, onSave)
        }

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)

        Column(
            modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(GoatTokens.HeaderEdgePadding),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (activeConflict != null && activeConflict.noteId == editorState.draft.noteId) {
                NoteConflictBannerView(activeConflict, isResolvingConflict, onResolveConflict)
            }
            editorState.validationError?.let { error ->
                Text(error, style = MaterialTheme.typography.bodySmall, color = colors.danger, modifier = Modifier.padding(horizontal = 4.dp))
            }
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                NoteEditorMode.entries.forEach { mode ->
                    GoatFilterPill(mode.displayTitle, editorState.mode == mode, onClick = { onModeChange(mode) })
                }
                if (editorState.isNewNote) {
                    Spacer(modifier = Modifier.width(8.dp))
                    NoteItemKind.entries.forEach { kind ->
                        GoatFilterPill(kind.displayTitle, editorState.kind == kind, onClick = { onKindChange(kind) })
                    }
                }
            }

            if (editorState.mode == NoteEditorMode.WRITE) {
                OutlinedTextField(
                    value = editorState.draft.title,
                    onValueChange = onTitleChange,
                    placeholder = { Text("Note title", color = colors.foregroundTertiary) },
                    singleLine = true,
                    textStyle = MaterialTheme.typography.titleMedium,
                    shape = RoundedCornerShape(12.dp),
                    colors = fieldColors,
                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    OutlinedTextField(
                        value = editorState.tagInput,
                        onValueChange = onTagInputChange,
                        placeholder = { Text("Add tag (e.g. ios)", color = colors.foregroundTertiary) },
                        singleLine = true,
                        shape = RoundedCornerShape(12.dp),
                        colors = fieldColors,
                        modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                    )
                    NotesSecondaryButton("Add Tag", onClick = onAddTag)
                }
                if (editorState.draft.tags.isNotEmpty()) {
                    Row(
                        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        editorState.draft.tags.forEach { tag ->
                            Surface(
                                shape = CircleShape,
                                color = colors.groupedCard,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .clickable(role = Role.Button) { onRemoveTag(tag) },
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    Text("#$tag", style = MaterialTheme.typography.labelMedium, color = colors.foreground)
                                    Icon(Icons.Rounded.Close, "Remove tag $tag", tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
                                }
                            }
                        }
                    }
                }
                Text("Markdown body", style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                OutlinedTextField(
                    value = editorState.draft.body,
                    onValueChange = onBodyChange,
                    textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                    shape = RoundedCornerShape(12.dp),
                    colors = fieldColors,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 220.dp),
                )
            } else {
                NoteMarkdownPreviewCard(draft = editorState.draft)
            }
        }
    }
}

@Composable
private fun NoteMarkdownPreviewCard(draft: NoteDraft, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val lines = remember(draft.body) { draft.body.lines() }
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(draft.title.ifEmpty { "(Untitled)" }, style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            if (draft.tags.isNotEmpty()) {
                Row(modifier = Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    draft.tags.forEach { tag -> GoatSemanticBadge("#$tag", colors.groupedCard, colors.foregroundMuted) }
                }
            }
            if (draft.body.trim().isEmpty()) {
                Text("Nothing to preview yet.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    var inFence = false
                    lines.forEach { rawLine ->
                        val trimmed = rawLine.trimStart()
                        when {
                            trimmed.startsWith("```") -> inFence = !inFence
                            inFence -> Text(rawLine, style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace), color = colors.foreground)
                            trimmed.startsWith("#") -> Text(trimmed.trimStart('#').trim(), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                            trimmed.startsWith("- ") || trimmed.startsWith("* ") -> Text("• ${trimmed.drop(2)}", style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                            trimmed.startsWith("> ") -> Text(trimmed.drop(2), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                            trimmed.isNotEmpty() -> Text(rawLine, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                        }
                    }
                }
            }
        }
    }
}
