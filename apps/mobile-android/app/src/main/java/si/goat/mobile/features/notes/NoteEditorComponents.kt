package si.goat.mobile.features.notes

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Redo
import androidx.compose.material.icons.automirrored.filled.Undo
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material.icons.filled.CheckBoxOutlineBlank
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.components.DomainButton
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.RichMarkdownImage

/** Where a note's images load from. A reconnect loads the ones that failed again. */
internal data class NoteImages(
    val host: NoteImageHost,
    val environmentId: String,
    val notePath: String,
    val machineLabel: String,
    val connected: Boolean,
)

/** Native Compose markdown reader matching RN `NoteMarkdown` (`NoteRouteScreen.tsx:669-705`). */
@Composable
internal fun NoteMarkdownReader(
    body: String,
    checkboxesEnabled: Boolean,
    onToggleCheckbox: (NoteCheckboxSlot) -> Unit,
    onOpenLink: (String) -> Unit,
    modifier: Modifier = Modifier,
    images: NoteImages? = null,
) {
    val colors = GoatTheme.colors
    val blocks = remember(body) { parseNoteMarkdownBlocks(body) }
    val gallery = remember(blocks, images?.notePath) {
        blocks.filterIsInstance<NoteMarkdownBlock.Image>()
            .filter { images != null && isNoteImageSource(images.notePath, it.href) }
            .map { MarkdownImageRef(it.href, it.alt, title = null) }
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (blocks.isEmpty()) {
                Text(
                    text = stringResource(R.string.a8_notes_empty_note),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundTertiary,
                )
            } else {
                blocks.forEach { block ->
                    when (block) {
                        is NoteMarkdownBlock.Heading -> {
                            val style = when (block.level) {
                                1 -> MaterialTheme.typography.headlineSmall
                                2 -> MaterialTheme.typography.titleLarge
                                else -> MaterialTheme.typography.titleMedium
                            }
                            Text(
                                text = renderInlineMarkdown(block.text, colors.groupedCard, colors.link, onOpenLink),
                                style = style,
                                color = colors.foreground,
                            )
                        }
                        is NoteMarkdownBlock.TaskItem -> {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(10.dp))
                                    .then(
                                        if (checkboxesEnabled) {
                                            Modifier.clickable(role = Role.Checkbox) {
                                                onToggleCheckbox(block.slot)
                                            }
                                        } else {
                                            Modifier
                                        },
                                    )
                                    .padding(vertical = 4.dp),
                                verticalAlignment = Alignment.Top,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Icon(
                                    imageVector = if (block.slot.checked) {
                                        Icons.Filled.CheckBox
                                    } else {
                                        Icons.Filled.CheckBoxOutlineBlank
                                    },
                                    contentDescription = stringResource(
                                        if (block.slot.checked) {
                                            R.string.a8_notes_checkbox_checked
                                        } else {
                                            R.string.a8_notes_checkbox_unchecked
                                        },
                                        block.slot.label,
                                    ),
                                    tint = if (block.slot.checked) colors.primary else colors.foregroundMuted,
                                    modifier = Modifier.padding(top = 1.dp).size(20.dp),
                                )
                                Text(
                                    text = renderInlineMarkdown(block.slot.label, colors.groupedCard, colors.link, onOpenLink),
                                    style = MaterialTheme.typography.bodyLarge.copy(
                                        textDecoration = if (block.slot.checked) {
                                            TextDecoration.LineThrough
                                        } else {
                                            TextDecoration.None
                                        },
                                    ),
                                    color = if (block.slot.checked) colors.foregroundMuted else colors.foreground,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                        is NoteMarkdownBlock.BulletItem -> {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalAlignment = Alignment.Top,
                            ) {
                                Text("•", style = MaterialTheme.typography.bodyLarge, color = colors.foregroundMuted)
                                Text(
                                    text = renderInlineMarkdown(block.text, colors.groupedCard, colors.link, onOpenLink),
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = colors.foreground,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                        is NoteMarkdownBlock.Quote -> {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(colors.groupedCard)
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                            ) {
                                Text(
                                    text = renderInlineMarkdown(block.text, colors.card, colors.link, onOpenLink),
                                    style = MaterialTheme.typography.bodyMedium.copy(fontStyle = FontStyle.Italic),
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                        is NoteMarkdownBlock.CodeBlock -> {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(10.dp))
                                    .background(colors.groupedCard)
                                    .padding(12.dp),
                            ) {
                                Text(
                                    text = block.code,
                                    style = GoatTokens.MonoStyle,
                                    color = colors.foreground,
                                )
                            }
                        }
                        is NoteMarkdownBlock.MediaLink -> {
                            NoteFileLink(block.label) { onOpenLink(block.href) }
                        }
                        is NoteMarkdownBlock.Image -> {
                            val image = MarkdownImageRef(block.href, block.alt, title = null)
                            if (images != null && image in gallery) {
                                NoteInlineImage(image, gallery, images)
                            } else {
                                NoteFileLink(noteImageLabel(image).ifEmpty { block.href }) { onOpenLink(block.href) }
                            }
                        }
                        is NoteMarkdownBlock.Table -> {
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = colors.card,
                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .horizontalScroll(rememberScrollState()),
                                ) {
                                    NoteMarkdownTableRow(
                                        cells = block.headers,
                                        isHeader = true,
                                        onOpenLink = onOpenLink,
                                    )
                                    block.rows.forEach { row ->
                                        HorizontalDivider(color = colors.divider, thickness = 0.5.dp)
                                        NoteMarkdownTableRow(
                                            cells = row,
                                            isHeader = false,
                                            onOpenLink = onOpenLink,
                                        )
                                    }
                                }
                            }
                        }
                        is NoteMarkdownBlock.Paragraph -> {
                            Text(
                                text = renderInlineMarkdown(block.text, colors.groupedCard, colors.link, onOpenLink),
                                style = MaterialTheme.typography.bodyLarge,
                                color = colors.foreground,
                            )
                        }
                        NoteMarkdownBlock.HorizontalRule -> {
                            HorizontalDivider(color = colors.divider, thickness = 0.5.dp)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun NoteFileLink(label: String, onClick: () -> Unit) {
    Text(
        text = label,
        style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
        color = GoatTheme.colors.link,
        modifier = Modifier
            .clickable(role = Role.Button, onClick = onClick)
            .padding(vertical = 4.dp),
    )
}

@Composable
private fun NoteInlineImage(image: MarkdownImageRef, gallery: List<MarkdownImageRef>, images: NoteImages) {
    val scope = remember(images.host, images.environmentId, images.machineLabel) {
        RichContentScope(images.host, images.environmentId, threadId = null, machineLabel = images.machineLabel)
    }
    var wasConnected by remember { mutableStateOf(images.connected) }
    var reconnects by remember { mutableIntStateOf(0) }
    LaunchedEffect(images.connected) {
        if (images.connected && !wasConnected) reconnects += 1
        wasConnected = images.connected
    }
    ProvideRichContent(scope) {
        key(reconnects) { RichMarkdownImage(image = image, gallery = gallery) }
    }
}

/** Multiline markdown editor matching RN `NoteRouteScreen.tsx:601-614`; [NoteLiveEditor] formats the same field. */
@Composable
internal fun NoteMarkdownEditor(
    value: TextFieldValue,
    onValueChange: (TextFieldValue) -> Unit,
    enabled: Boolean,
    modifier: Modifier = Modifier,
    textStyle: TextStyle = MaterialTheme.typography.bodyLarge,
    visualTransformation: VisualTransformation = VisualTransformation.None,
    onTextLayout: (TextLayoutResult) -> Unit = {},
    textModifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val editorA11y = stringResource(R.string.a8_notes_markdown_a11y)
    val editorPlaceholder = stringResource(R.string.a8_notes_editor_placeholder)
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        textStyle = textStyle.copy(
            color = colors.foreground,
            fontFamily = FontFamily.SansSerif,
        ),
        visualTransformation = visualTransformation,
        onTextLayout = onTextLayout,
        cursorBrush = SolidColor(colors.focus),
        modifier = modifier
            .fillMaxWidth()
            .semantics { contentDescription = editorA11y },
        decorationBox = { inner ->
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 240.dp)
                    .clip(RoundedCornerShape(GoatTokens.CardRadius))
                    .background(colors.card)
                    .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
                    .padding(16.dp),
                contentAlignment = Alignment.TopStart,
            ) {
                if (value.text.isEmpty()) {
                    Text(
                        text = editorPlaceholder,
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundTertiary,
                    )
                }
                Box(textModifier) { inner() }
            }
        },
    )
}

/**
 * Formatting toolbar matching RN `live-editor/NoteEditorToolbar.tsx:38-127`.
 */
@Composable
internal fun NoteEditorToolbar(
    showSource: Boolean,
    canToggleSource: Boolean,
    disabled: Boolean,
    canUndo: Boolean,
    canRedo: Boolean,
    saveLabel: String?,
    saveDisabled: Boolean,
    onFormat: (NoteFormatCommand) -> Unit,
    onUndo: () -> Unit,
    onRedo: () -> Unit,
    onToggleSource: () -> Unit,
    onSave: () -> Unit,
    onHideKeyboard: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(modifier = Modifier.fillMaxWidth().background(colors.screen)) {
        HorizontalDivider(color = colors.border, thickness = 0.5.dp)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 4.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                ToolbarGlyphButton("B", stringResource(R.string.a8_notes_toolbar_bold), disabled, FontWeight.Bold, FontStyle.Normal) {
                    onFormat(NoteFormatCommand.BOLD)
                }
                ToolbarGlyphButton("I", stringResource(R.string.a8_notes_toolbar_italic), disabled, FontWeight.Normal, FontStyle.Italic) {
                    onFormat(NoteFormatCommand.ITALIC)
                }
                ToolbarGlyphButton("H", stringResource(R.string.a8_notes_toolbar_heading), disabled, FontWeight.Bold, FontStyle.Normal) {
                    onFormat(NoteFormatCommand.HEADING)
                }
                ToolbarGlyphButton("•", stringResource(R.string.a8_notes_toolbar_bullet), disabled, FontWeight.Normal, FontStyle.Normal) {
                    onFormat(NoteFormatCommand.BULLET)
                }
                ToolbarGlyphButton("☐", stringResource(R.string.a8_notes_toolbar_checklist), disabled, FontWeight.Normal, FontStyle.Normal) {
                    onFormat(NoteFormatCommand.TASK)
                }
                ToolbarIconButton(Icons.AutoMirrored.Filled.Undo, stringResource(R.string.a8_notes_toolbar_undo), enabled = !disabled && canUndo, onClick = onUndo)
                ToolbarIconButton(Icons.AutoMirrored.Filled.Redo, stringResource(R.string.a8_notes_toolbar_redo), enabled = !disabled && canRedo, onClick = onRedo)
                ToolbarIconButton(
                    icon = Icons.Filled.Code,
                    contentDescription = stringResource(R.string.a8_notes_toolbar_show_markdown),
                    enabled = canToggleSource,
                    selected = showSource,
                    onClick = onToggleSource,
                )
            }
            if (saveLabel != null) {
                Box(
                    modifier = Modifier
                        .padding(start = 4.dp)
                        .clip(CircleShape)
                        .background(if (saveDisabled) colors.groupedCard else colors.primary)
                        .clickable(enabled = !saveDisabled, role = Role.Button, onClick = onSave)
                        .semantics(mergeDescendants = true) { contentDescription = saveLabel }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        text = saveLabel,
                        style = MaterialTheme.typography.labelLarge,
                        color = if (saveDisabled) colors.foregroundMuted else colors.onPrimary,
                    )
                }
            }
            ToolbarIconButton(
                icon = Icons.Filled.KeyboardArrowDown,
                contentDescription = stringResource(R.string.a8_notes_toolbar_hide_keyboard),
                enabled = true,
                onClick = onHideKeyboard,
            )
        }
    }
}

@Composable
private fun ToolbarGlyphButton(
    glyph: String,
    label: String,
    disabled: Boolean,
    fontWeight: FontWeight,
    fontStyle: FontStyle,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .width(40.dp)
            .height(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .clickable(enabled = !disabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = glyph,
            fontSize = 18.sp,
            fontWeight = fontWeight,
            fontStyle = fontStyle,
            color = if (disabled) colors.foregroundTertiary else colors.foreground,
        )
    }
}

@Composable
private fun ToolbarIconButton(
    icon: ImageVector,
    contentDescription: String,
    enabled: Boolean,
    selected: Boolean = false,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .width(40.dp)
            .height(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { this.contentDescription = contentDescription },
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(36.dp)
                .clip(CircleShape)
                .background(if (selected) colors.primary else colors.screen.copy(alpha = 0f)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = when {
                    !enabled -> colors.foregroundTertiary
                    selected -> colors.onPrimary
                    else -> colors.foreground
                },
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/** The computer a link names, by id or by name. A name two computers share says nothing, so neither is guessed. */
internal fun noteLinkDestination(environmentId: String, link: NoteThreadLink, hosts: List<HostConnectionSummary>): String? {
    val host = link.host ?: return HostScopedThreadId.parse(link.threadId, environmentId).environmentId
    return hosts.firstOrNull { it.id == host }?.id ?: hosts.filter { it.name == host }.singleOrNull()?.id
}

/** The workspace names threads by computer and thread id, while a note keeps the thread's own id. */
internal fun noteLinkedThread(destination: String, threadId: String, threads: List<ThreadSummary>): ThreadSummary? {
    val wanted = HostScopedThreadId.parse(threadId, destination)
    return threads.firstOrNull { HostScopedThreadId.parse(it.id, it.environmentId.ifEmpty { destination }) == wanted }
}

/**
 * Linked thread card matching RN `NoteLinkedThread.tsx:14-61`.
 * Hides "Open thread" when destination is unknown or `Thread` is not registered in [LocalGoatNavigator].
 */
@Composable
internal fun NoteLinkedThreadCard(
    environmentId: String,
    link: NoteThreadLink,
    hosts: List<HostConnectionSummary>,
    threads: List<ThreadSummary>,
) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val destination = noteLinkDestination(environmentId, link, hosts)
    val threadShell = destination?.let { noteLinkedThread(it, link.threadId, threads) }
    val presentation = noteThreadPresentation(link, threadShell?.title)

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = presentation.label.resolve(),
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
            )
            Text(
                text = presentation.status.resolve(),
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            val summary = link.lastResult?.summary
            if (!summary.isNullOrBlank()) {
                Text(
                    text = summary,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                )
            }
            if (destination != null && navigator.canOpen(GoatRouteName.Thread)) {
                DomainButton(
                    label = stringResource(R.string.a8_notes_open_thread),
                    tone = DomainButtonTone.Secondary,
                    onClick = {
                        navigator.selectDetail(
                            GoatRoute.Thread(
                                GoatThreadTarget.Existing(GoatThreadRef(destination, HostScopedThreadId.parse(link.threadId, destination).threadId)),
                            ),
                        )
                    },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        }
    }
}

@Composable
private fun NoteMarkdownTableRow(
    cells: List<String>,
    isHeader: Boolean,
    onOpenLink: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .background(if (isHeader) colors.groupedCard else colors.card)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        cells.forEach { cell ->
            Text(
                text = renderInlineMarkdown(cell, colors.groupedCard, colors.link, onOpenLink),
                style = if (isHeader) {
                    MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold)
                } else {
                    MaterialTheme.typography.bodySmall
                },
                color = colors.foreground,
                modifier = Modifier.widthIn(min = 84.dp, max = 220.dp),
            )
        }
    }
}

private val INLINE_TOKEN_REGEX =
    Regex("(`[^`]+`|\\*\\*[^*]+\\*\\*|~~[^~]+~~|\\*[^*]+\\*|!?\\[([^\\]]*)]\\(([^)]+)\\)|(https?://[^\\s<>()]+))")

private fun renderInlineMarkdown(
    text: String,
    codeBackground: androidx.compose.ui.graphics.Color,
    linkColor: androidx.compose.ui.graphics.Color,
    onOpenLink: (String) -> Unit,
): AnnotatedString = buildAnnotatedString {
    var cursor = 0
    for (match in INLINE_TOKEN_REGEX.findAll(text)) {
        if (match.range.first > cursor) {
            append(text.substring(cursor, match.range.first))
        }
        val token = match.value
        val bareUrl = match.groupValues[4]
        when {
            token.startsWith("`") && token.endsWith("`") -> {
                pushStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = codeBackground))
                append(token.substring(1, token.length - 1))
                pop()
            }
            token.startsWith("**") && token.endsWith("**") -> {
                pushStyle(SpanStyle(fontWeight = FontWeight.Bold))
                append(token.substring(2, token.length - 2))
                pop()
            }
            token.startsWith("~~") && token.endsWith("~~") -> {
                pushStyle(SpanStyle(textDecoration = TextDecoration.LineThrough))
                append(token.substring(2, token.length - 2))
                pop()
            }
            token.startsWith("*") && token.endsWith("*") -> {
                pushStyle(SpanStyle(fontStyle = FontStyle.Italic))
                append(token.substring(1, token.length - 1))
                pop()
            }
            token.startsWith("[") || token.startsWith("![") -> {
                val href = match.groupValues[3]
                // Headings, tasks and table cells show an image as a link; paragraphs, bullets and quotes draw it.
                val label = match.groupValues[2].ifEmpty { href.substringAfterLast('/') }
                withLink(
                    LinkAnnotation.Clickable(
                        tag = "note_link",
                        styles = TextLinkStyles(
                            style = SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline),
                        ),
                        linkInteractionListener = { onOpenLink(href) },
                    ),
                ) {
                    append(label)
                }
            }
            bareUrl.isNotEmpty() -> {
                val cleanUrl = bareUrl.trimEnd('.', ',', ';', ')', ']')
                withLink(
                    LinkAnnotation.Clickable(
                        tag = "note_url",
                        styles = TextLinkStyles(
                            style = SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline),
                        ),
                        linkInteractionListener = { onOpenLink(cleanUrl) },
                    ),
                ) {
                    append(cleanUrl)
                }
                if (cleanUrl.length < bareUrl.length) {
                    append(bareUrl.substring(cleanUrl.length))
                }
            }
            else -> append(token)
        }
        cursor = match.range.last + 1
    }
    if (cursor < text.length) {
        append(text.substring(cursor))
    }
}
