package si.goat.mobile.features.notes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.CheckBox
import androidx.compose.material.icons.rounded.CheckBoxOutlineBlank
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.theme.GoatColorTokens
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

/** Fixed 52dp header for the Notes & Artifacts catalog surface with borderless monochrome actions. */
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
        Text(
            text = noteCount.toString(),
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundMuted,
        )
        Spacer(modifier = Modifier.weight(1f))
        IconButton(onClick = onCreateNew, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(
                imageVector = Icons.Rounded.Add,
                contentDescription = "New note",
                tint = colors.foreground,
                modifier = Modifier.size(22.dp),
            )
        }
    }
}

/** Flat neutral catalog card displaying note metadata, tags, pin state, and revision number (`>= 12sp`, zero pill soup). */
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
                Text(
                    text = "v${note.version}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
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
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = note.kind.displayTitle,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
                note.tags.take(4).forEach { tag ->
                    Text(
                        text = "#$tag",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                    )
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
    Column(
        modifier = modifier
            .clip(RoundedCornerShape(10.dp))
            .background(colors.groupedCard)
            .padding(10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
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
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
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
    isDeleting: Boolean = false,
) {
    val colors = GoatTheme.colors
    val fieldColors = notesFieldColors()
    val isLocked = editorState.isSaving || isResolvingConflict || isDeleting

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
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            NotesSecondaryButton("Close", enabled = !isLocked, onClick = onClose)
            Spacer(modifier = Modifier.weight(1f))
            if (!editorState.isNewNote) {
                Text(
                    text = "v${editorState.draft.baseVersion}${if (editorState.draft.dirty) " · Unsaved" else ""}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
                IconButton(
                    onClick = onDelete,
                    enabled = !isLocked,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.Rounded.DeleteOutline, contentDescription = "Delete note", tint = colors.danger)
                }
            }
            NotesPrimaryButton(if (editorState.isSaving) "Saving..." else "Save", !isLocked, onSave)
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
                        GoatFilterPill(
                            kind.displayTitle,
                            editorState.kind == kind,
                            onClick = { if (!isLocked) onKindChange(kind) },
                        )
                    }
                }
            }

            if (editorState.mode == NoteEditorMode.WRITE) {
                val editable = !isLocked
                OutlinedTextField(
                    value = editorState.draft.title,
                    onValueChange = onTitleChange,
                    enabled = editable,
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
                        enabled = editable,
                        placeholder = { Text("Add tag (e.g. ios)", color = colors.foregroundTertiary) },
                        singleLine = true,
                        shape = RoundedCornerShape(12.dp),
                        colors = fieldColors,
                        modifier = Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget),
                    )
                    NotesSecondaryButton("Add Tag", enabled = editable, onClick = onAddTag)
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
                                    .clickable(enabled = editable, role = Role.Button) { onRemoveTag(tag) },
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
                    enabled = editable,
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
    val blocks = remember(draft.body) { NotesMarkdownParser.parse(draft.body) }
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(
                text = draft.title.ifEmpty { "(Untitled)" },
                style = MaterialTheme.typography.headlineSmall,
                color = colors.foreground,
            )
            if (draft.tags.isNotEmpty()) {
                Row(
                    modifier = Modifier.horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    draft.tags.forEach { tag ->
                        Text(
                            text = "#$tag",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
            }
            if (blocks.isEmpty()) {
                Text("Nothing to preview yet.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            } else {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    blocks.forEach { block ->
                        when (block) {
                            is NotesMarkdownBlock.Heading -> {
                                val style = when (block.level) {
                                    1 -> MaterialTheme.typography.headlineSmall
                                    2 -> MaterialTheme.typography.titleLarge
                                    3 -> MaterialTheme.typography.titleMedium
                                    else -> MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold)
                                }
                                Text(
                                    text = buildMarkdownAnnotatedString(block.inlines, colors),
                                    style = style,
                                    color = colors.foreground,
                                )
                            }

                            is NotesMarkdownBlock.Paragraph -> {
                                Text(
                                    text = buildMarkdownAnnotatedString(block.inlines, colors),
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = colors.foreground,
                                )
                            }

                            is NotesMarkdownBlock.BulletItem -> {
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalAlignment = Alignment.Top,
                                ) {
                                    Text("•", style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                                    Text(
                                        text = buildMarkdownAnnotatedString(block.inlines, colors),
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = colors.foreground,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }

                            is NotesMarkdownBlock.OrderedItem -> {
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalAlignment = Alignment.Top,
                                ) {
                                    Text(
                                        text = "${block.number}.",
                                        style = GoatTokens.TabularNumericStyle,
                                        color = colors.foregroundMuted,
                                    )
                                    Text(
                                        text = buildMarkdownAnnotatedString(block.inlines, colors),
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = colors.foreground,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }

                            is NotesMarkdownBlock.TaskItem -> {
                                Row(
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    verticalAlignment = Alignment.Top,
                                ) {
                                    Icon(
                                        imageVector = if (block.checked) Icons.Rounded.CheckBox else Icons.Rounded.CheckBoxOutlineBlank,
                                        contentDescription = if (block.checked) "Completed task" else "Open task",
                                        tint = if (block.checked) colors.foreground else colors.foregroundMuted,
                                        modifier = Modifier.padding(top = 2.dp).size(16.dp),
                                    )
                                    Text(
                                        text = buildMarkdownAnnotatedString(block.inlines, colors),
                                        style = MaterialTheme.typography.bodyMedium.copy(
                                            textDecoration = if (block.checked) TextDecoration.LineThrough else TextDecoration.None,
                                        ),
                                        color = if (block.checked) colors.foregroundMuted else colors.foreground,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                            }

                            is NotesMarkdownBlock.BlockQuote -> {
                                // Recessed Precision §9 / FE-SIDE-ACCENT-01: full 1dp border, zero side accent bar.
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = colors.groupedCard,
                                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Column(
                                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                        verticalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        block.lines.forEach { quoteInlines ->
                                            Text(
                                                text = buildMarkdownAnnotatedString(quoteInlines, colors),
                                                style = MaterialTheme.typography.bodyMedium,
                                                color = colors.foregroundMuted,
                                            )
                                        }
                                    }
                                }
                            }

                            is NotesMarkdownBlock.CodeBlock -> {
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = colors.groupedCard,
                                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                    modifier = Modifier.fillMaxWidth(),
                                ) {
                                    Column(
                                        modifier = Modifier.padding(12.dp),
                                        verticalArrangement = Arrangement.spacedBy(6.dp),
                                    ) {
                                        if (!block.language.isNullOrEmpty()) {
                                            Text(
                                                text = block.language,
                                                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                                                color = colors.foregroundMuted,
                                            )
                                        }
                                        Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                                            Text(
                                                text = block.code,
                                                style = GoatTokens.MonoStyle,
                                                color = colors.foreground,
                                            )
                                        }
                                    }
                                }
                            }

                            NotesMarkdownBlock.HorizontalRule -> {
                                HorizontalDivider(
                                    modifier = Modifier.padding(vertical = 4.dp),
                                    thickness = GoatTokens.BorderWidth,
                                    color = colors.border,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun buildMarkdownAnnotatedString(
    inlines: List<NotesMarkdownInline>,
    colors: GoatColorTokens,
): AnnotatedString = buildAnnotatedString {
    inlines.forEach { inline ->
        when (inline) {
            is NotesMarkdownInline.Plain -> append(inline.text)
            is NotesMarkdownInline.Bold -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                append(inline.text)
            }
            is NotesMarkdownInline.Italic -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                append(inline.text)
            }
            is NotesMarkdownInline.Strikethrough -> withStyle(
                SpanStyle(textDecoration = TextDecoration.LineThrough, color = colors.foregroundMuted),
            ) {
                append(inline.text)
            }
            is NotesMarkdownInline.InlineCode -> withStyle(
                SpanStyle(
                    fontFamily = FontFamily.Monospace,
                    fontSize = 13.sp,
                    background = colors.groupedCard,
                    color = colors.foreground,
                ),
            ) {
                append(" ${inline.code} ")
            }
            is NotesMarkdownInline.Link -> withStyle(
                SpanStyle(
                    color = colors.link,
                    textDecoration = TextDecoration.Underline,
                ),
            ) {
                append(inline.label)
            }
        }
    }
}
