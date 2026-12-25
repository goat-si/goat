package si.goat.mobile.features.threads.detail

import si.goat.mobile.designsystem.theme.LocalGoatMarks
import si.goat.mobile.features.richcontent.rememberMessageLinkHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatChip
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.LocalGoatColors
import si.goat.mobile.designsystem.theme.readerTextStyle
import si.goat.mobile.features.richcontent.markdown.LocalInsideSelectionContainer
import si.goat.mobile.features.richcontent.markdown.MAX_DETAILS_NESTING_DEPTH
import si.goat.mobile.features.richcontent.markdown.MarkdownDetailsFold
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.richcontent.markdown.RichListLayout
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.richBlocksToMarkdown
import si.goat.mobile.features.richcontent.markdown.listMarker
import si.goat.mobile.features.richcontent.selection.LinkPress
import si.goat.mobile.features.richcontent.selection.MessageSelectionContainer
import si.goat.mobile.features.richcontent.selection.SelectionBlock
import si.goat.mobile.features.richcontent.selection.asSelectionBlock
import si.goat.mobile.features.richcontent.selection.watchLinkPress
import si.goat.mobile.features.threads.composer.ComposerInlineTokens
import si.goat.mobile.features.threads.composer.ComposerMentionLinks
import kotlin.math.min

internal val CODE_WELL_RADIUS = 10.dp
internal val THREAD_REF_CHIP_RADIUS = 6.dp
internal const val USER_BUBBLE_MAX_WIDTH_FRACTION = 0.85f
internal const val THREAD_REF_CHIP_KEY_PREFIX = "goat_thread_ref_"
internal const val THREAD_REF_MAX_LABEL_CHARS = 28

/**
 * Bounded LRU cache for parsed Markdown blocks so 120Hz LazyColumn recycling across 10+ history
 * pages hits memory in O(1) instead of re-parsing Markdown on scroll frames. Delegates directly
 * to [parseMarkdownBlocks] (which routes through Rust `markdown_ffi` via `parseRichBlocks`).
 */
internal object ThreadMarkdownBlockCache {
    private const val MAX_ENTRIES: Int = 512
    private const val MAX_CACHED_CHARS: Int = 32_768
    private val lock = Any()
    private val lru = object : LinkedHashMap<String, List<MarkdownBlock>>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, List<MarkdownBlock>>?): Boolean =
            size > MAX_ENTRIES
    }
    var parseCount: Long = 0L
        private set

    fun getOrParse(markdown: String): List<MarkdownBlock> {
        if (markdown.length > MAX_CACHED_CHARS) {
            synchronized(lock) { parseCount += 1L }
            return parseMarkdownBlocks(markdown)
        }
        synchronized(lock) {
            lru[markdown]?.let { return it }
        }
        val parsed = parseMarkdownBlocks(markdown)
        synchronized(lock) {
            parseCount += 1L
            lru[markdown] = parsed
        }
        return parsed
    }

    fun clear() {
        synchronized(lock) {
            lru.clear()
        }
    }

    internal fun cachedEntryCountForTests(): Int = synchronized(lock) { lru.size }

    internal fun clearForTests() {
        synchronized(lock) {
            lru.clear()
            parseCount = 0L
        }
    }
}

@Composable
internal fun MarkdownMessageBody(
    markdown: String,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)? = null,
    inCardContainer: Boolean = false,
    mutedProse: Boolean = false,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val blocks = remember(markdown) { ThreadMarkdownBlockCache.getOrParse(markdown) }
    val proseColor = if (mutedProse) colors.foregroundMuted else colors.foreground

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        blocks.forEach { block ->
            when (block) {
                is MarkdownBlock.Heading -> {
                    val headingStyle = when (block.level) {
                        1 -> MaterialTheme.typography.headlineSmall
                        2 -> MaterialTheme.typography.titleLarge
                        else -> MaterialTheme.typography.titleMedium
                    }
                    val presentation = styleInlineMarkdownPresentation(
                        raw = block.text,
                        onOpenThreadLink = onOpenThreadLink,
                    )
                    val inlineContent = remember(presentation.threadChips, colors) {
                        threadRefInlineContent(presentation.threadChips, colors)
                    }
                    Text(
                        text = presentation.annotated,
                        inlineContent = inlineContent,
                        style = headingStyle,
                        color = proseColor,
                    )
                }
                is MarkdownBlock.Bullet -> {
                    val presentation = styleInlineMarkdownPresentation(
                        raw = block.text,
                        onOpenThreadLink = onOpenThreadLink,
                    )
                    val inlineContent = remember(presentation.threadChips, colors) {
                        threadRefInlineContent(presentation.threadChips, colors)
                    }
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(text = "•", style = MaterialTheme.typography.bodyLarge, color = colors.foregroundMuted)
                        Text(
                            text = presentation.annotated,
                            inlineContent = inlineContent,
                            style = MaterialTheme.typography.bodyLarge,
                            color = proseColor,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    val presentation = styleInlineMarkdownPresentation(
                        raw = block.text,
                        onOpenThreadLink = onOpenThreadLink,
                    )
                    val inlineContent = remember(presentation.threadChips, colors) {
                        threadRefInlineContent(presentation.threadChips, colors)
                    }
                    Text(
                        text = presentation.annotated,
                        inlineContent = inlineContent,
                        style = MaterialTheme.typography.bodyLarge,
                        color = proseColor,
                    )
                }
                is MarkdownBlock.CodeBlock -> CodeBlockCard(
                    language = block.language,
                    code = block.code,
                    inCardContainer = inCardContainer,
                    onCopy = {
                        clipboard.setText(AnnotatedString(block.code))
                        onCopyCode(block.code)
                    },
                )
            }
        }
    }
}

/** One block of a message the person wrote. [source] is its Markdown as typed. */
private class UserMessageBlock(val block: RichBlock, val source: String, val drawnHere: Boolean)

/**
 * The blocks of [markdown]. This screen draws the ones with a skill, a mention, a file or a thread link, since only it styles
 * those, quotes, whose lists the shared renderer shows without their numbers, and code, which stays code: a visual somebody
 * pasted is not run. [RichMarkdownDocument] draws all others.
 */
private fun userMessageBlocks(markdown: String): List<UserMessageBlock> {
    val blocks = RichMarkdownBlockCache.getOrParse(markdown).blocks
    return blocks.mapIndexed { index, block ->
        val start = blockLineStart(markdown, block.sourceOffset)
        val end = blocks.getOrNull(index + 1)?.let { blockLineStart(markdown, it.sourceOffset) }?.coerceAtLeast(start) ?: markdown.length
        UserMessageBlock(block, markdown.substring(start, end).trimEnd(), isDrawnHere(block, atStart = index == 0))
    }
}

/** A list is drawn here as soon as one of its items holds such a block, however deep. */
private fun isDrawnHere(block: RichBlock, atStart: Boolean = false): Boolean = when (block) {
    is RichBlock.Fence, is RichBlock.Details, is RichBlock.Quote, is RichBlock.ArtifactTemplate -> true
    is RichBlock.Paragraph -> hasComposerTokens(block.text, atStart)
    is RichBlock.Heading -> hasComposerTokens(block.text)
    is RichBlock.ListBlock -> block.items.any { item -> item.blocks.any { isDrawnHere(it) } }
    is RichBlock.Rule, is RichBlock.Table, is RichBlock.MathDisplay -> false
}

/** Where the line of [offset] starts. The Rust parser reports a block after its indentation, which decides how a list nests. */
internal fun blockLineStart(markdown: String, offset: Int): Int {
    val at = offset.coerceIn(0, markdown.length)
    var start = at
    while (start > 0 && markdown[start - 1] == ' ') start--
    return if (start == 0 || markdown[start - 1] == '\n') start else at
}

private val QUOTE_MARK = Regex("""^ {0,3}>[ \t]?""", RegexOption.MULTILINE)

/** The Rust parser hides everything between a "---" on the first line and the next one, as in a file. In a message both are rules. */
internal fun withoutFrontMatter(text: String): String = if (text.startsWith("---")) "\n$text" else text

private fun hasComposerTokens(text: String, atStart: Boolean = false): Boolean =
    "-thread://v1/" in text || ComposerMentionLinks.find(text).isNotEmpty() ||
        ComposerInlineTokens.collectComposerHighlightTokens(text, includeSlashCommands = atStart).isNotEmpty()

/** Rules, quote bars and table lines in a colour that shows on the bubble. The usual one is the bubble's own colour in the dark. */
internal fun bubbleColors(colors: GoatColorTokens): GoatColorTokens =
    colors.foregroundTertiary.copy(alpha = 0.4f).let { line -> colors.copy(border = line, divider = line) }

/** A message the person wrote, as Markdown with its skills, mentions and commands highlighted. */
@Composable
internal fun UserMessageMarkdown(
    text: String,
    messageId: String,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    foldDepth: Int = 0,
) {
    if (!LocalInsideSelectionContainer.current) {
        // One selection for the whole message, whichever of its blocks are drawn here.
        MessageSelectionContainer {
            CompositionLocalProvider(LocalInsideSelectionContainer provides true) { UserMessageMarkdown(text, messageId, onCopyCode, onOpenThreadLink, foldDepth) }
        }
        return
    }
    val markdown = remember(text) { withoutFrontMatter(text) }
    val blocks = remember(markdown) { userMessageBlocks(markdown) }
    val colors = GoatTheme.colors
    val inBubble = remember(colors) { bubbleColors(colors) }
    CompositionLocalProvider(LocalGoatColors provides inBubble) {
        // Dollar signs in a message are mostly shell variables and prices, so only a display formula is typeset.
        if (blocks.none { it.drawnHere || it.block is RichBlock.MathDisplay }) {
            RichMarkdownDocument(markdown = markdown, visualScopeId = messageId, mathRenderingEnabled = false)
        } else {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                blocks.forEachIndexed { index, part ->
                    key(index) {
                        // One size for all headings of a message, whichever of them holds a token.
                        if (part.drawnHere || part.block is RichBlock.Heading) {
                            UserMessageBlockView(part, messageId, atStart = index == 0, onCopyCode, onOpenThreadLink, foldDepth)
                        } else if (part.block is RichBlock.MathDisplay) {
                            RichMarkdownDocument(markdown = part.source, visualScopeId = "$messageId:$index")
                        } else {
                            RichMarkdownDocument(markdown = part.source, visualScopeId = "$messageId:$index", mathRenderingEnabled = false)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun UserMessageBlockView(
    part: UserMessageBlock,
    messageId: String,
    atStart: Boolean,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    foldDepth: Int,
    listDepth: Int = 0,
    /** The marker of the list item that starts with this block. */
    marker: String? = null,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val body = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground)
    when (val block = part.block) {
        is RichBlock.Heading -> {
            val size = readerTextStyle(TextStyle(fontSize = HEADING_SIZES[(block.level - 1).coerceIn(HEADING_SIZES.indices)])).fontSize
            UserMessageText(block.text, body.copy(fontSize = size, lineHeight = size * 1.32f, fontWeight = FontWeight.Bold), onOpenThreadLink, marker = marker)
        }
        is RichBlock.ListBlock -> RichListLayout(block, body, listDepth) { index, item ->
            item.blocks.forEachIndexed { at, child ->
                key(at) {
                    val nested = UserMessageBlock(child, richBlocksToMarkdown(listOf(child)), drawnHere = true)
                    val itemMarker = if (at == 0) listMarker(block, index, listDepth) else null
                    UserMessageBlockView(nested, "$messageId:$index.$at", atStart = false, onCopyCode, onOpenThreadLink, foldDepth, listDepth + 1, itemMarker)
                }
            }
        }
        is RichBlock.Quote -> Box(
            Modifier
                .fillMaxWidth()
                .drawBehind { drawRoundRect(colors.border, size = Size(3.dp.toPx(), size.height), cornerRadius = CornerRadius(2.dp.toPx())) }
                .padding(start = 13.dp),
        ) {
            val quoted = remember(part.source) { QUOTE_MARK.replace(part.source, "") }
            if (foldDepth < MAX_DETAILS_NESTING_DEPTH) {
                val muted = remember(colors) { colors.copy(foreground = colors.foregroundMuted) }
                CompositionLocalProvider(LocalGoatColors provides muted) {
                    UserMessageMarkdown(quoted, messageId, onCopyCode, onOpenThreadLink, foldDepth + 1)
                }
            } else {
                Text(quoted, style = body.copy(color = colors.foregroundMuted))
            }
        }
        is RichBlock.Fence -> CodeBlockCard(
            language = block.info.ifBlank { null },
            code = block.code,
            inCardContainer = true,
            onCopy = {
                clipboard.setText(AnnotatedString(block.code))
                onCopyCode(block.code)
            },
        )
        is RichBlock.Details -> if (foldDepth < MAX_DETAILS_NESTING_DEPTH) {
            MarkdownDetailsFold(summary = block.summary, initiallyOpen = block.open) {
                UserMessageMarkdown(block.body.trim('\r', '\n'), messageId, onCopyCode, onOpenThreadLink, foldDepth + 1)
            }
        } else {
            Text(part.source, style = body)
        }
        is RichBlock.Paragraph -> UserMessageText(block.text, body, onOpenThreadLink, allowSlashCommand = atStart && foldDepth == 0, marker = marker)
        is RichBlock.ArtifactTemplate -> UserMessageText(part.source, body, onOpenThreadLink)
        is RichBlock.Rule, is RichBlock.Table, is RichBlock.MathDisplay ->
            RichMarkdownDocument(part.source, visualScopeId = messageId, mathRenderingEnabled = block is RichBlock.MathDisplay)
    }
}

/** The sizes [RichMarkdownDocument] gives its headings. */
private val HEADING_SIZES = listOf(24.sp, 20.sp, 17.sp, 16.sp, 15.sp, 15.sp)

@Composable
private fun UserMessageText(
    text: String,
    style: TextStyle,
    onOpenThreadLink: ((String) -> Unit)?,
    modifier: Modifier = Modifier,
    allowSlashCommand: Boolean = false,
    marker: String? = null,
) {
    val colors = GoatTheme.colors
    val linkPress = remember { LinkPress() }
    val presentation = styleInlineMarkdownPresentation(
        raw = text,
        onOpenThreadLink = onOpenThreadLink,
        linkPress = linkPress,
        highlightComposerTokens = true,
        allowLeadingSlashCommand = allowSlashCommand,
    )
    val inlineContent = remember(presentation.threadChips, colors) { threadRefInlineContent(presentation.threadChips, colors) }
    val words = remember(presentation.annotated, marker) {
        presentation.annotated.asSelectionBlock(marker?.let(SelectionBlock::ListItem) ?: SelectionBlock.Paragraph)
    }
    Text(text = words, inlineContent = inlineContent, style = style, modifier = modifier.watchLinkPress(linkPress))
}

@Composable
internal fun CodeBlockCard(
    language: String?,
    code: String,
    inCardContainer: Boolean,
    onCopy: () -> Unit,
) {
    val colors = GoatTheme.colors
    val label = language ?: stringResource(R.string.b23t_code)
    val innerContent: @Composable () -> Unit = {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 12.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                DisableSelection {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                }
                var copied by remember { mutableStateOf(false) }
                LaunchedEffect(copied) {
                    if (copied) {
                        kotlinx.coroutines.delay(1_200)
                        copied = false
                    }
                }
                DisableSelection { GoatChip(
                    label = stringResource(if (copied) R.string.common_copied else R.string.action_copy),
                    leading = {
                        Icon(
                            imageVector = Icons.Outlined.ContentCopy,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(14.dp),
                        )
                    },
                    onClick = {
                        onCopy()
                        copied = true
                    },
                    modifier = Modifier.padding(vertical = 4.dp),
                ) }
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Text(
                text = remember(code) { AnnotatedString(code).asSelectionBlock() },
                style = GoatTokens.MonoStyle,
                color = colors.foreground,
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(12.dp),
            )
        }
    }

    if (inCardContainer) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.card, RoundedCornerShape(CODE_WELL_RADIUS)),
        ) {
            innerContent()
        }
    } else {
        Surface(
            shape = RoundedCornerShape(CODE_WELL_RADIUS),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            innerContent()
        }
    }
}

@Composable
internal fun styleInlineMarkdownPresentation(
    raw: String,
    onOpenThreadLink: ((String) -> Unit)? = null,
    highlightComposerTokens: Boolean = false,
    allowLeadingSlashCommand: Boolean = false,
    linkPress: LinkPress? = null,
): InlineMarkdownPresentation {
    val colors = GoatTheme.colors
    val marks = LocalGoatMarks.current
    val links = rememberMessageLinkHandler()
    return remember(raw, colors, marks, onOpenThreadLink, highlightComposerTokens, allowLeadingSlashCommand, links, linkPress) {
        buildInlineMarkdownPresentation(
            raw = raw,
            colors = colors,
            onOpenThreadLink = onOpenThreadLink?.let { open -> { id -> if (linkPress?.wasHeld != true) open(id) } },
            highlightComposerTokens = highlightComposerTokens,
            allowLeadingSlashCommand = allowLeadingSlashCommand,
            onOpenUrl = { url -> if (linkPress?.wasHeld != true) links.openUri(url) },
            markLook = { marks.look(it, colors) },
        )
    }
}

@Composable
internal fun styleInlineMarkdown(
    raw: String,
    onOpenThreadLink: ((String) -> Unit)? = null,
    highlightComposerTokens: Boolean = false,
    allowLeadingSlashCommand: Boolean = false,
): AnnotatedString = styleInlineMarkdownPresentation(
    raw = raw,
    onOpenThreadLink = onOpenThreadLink,
    highlightComposerTokens = highlightComposerTokens,
    allowLeadingSlashCommand = allowLeadingSlashCommand,
).annotated

/**
 * Renders `INLINE-THREAD-REF-01` chips: rounded `6dp` monochrome pill with `groupedCard` fill,
 * `1dp` hairline rim, `Icons.Outlined.Forum` monochrome icon, and bounded ellipsized label.
 */
internal fun threadRefInlineContent(
    chips: List<ThreadRefChipSpec>,
    colors: GoatColorTokens,
): Map<String, InlineTextContent> {
    if (chips.isEmpty()) return emptyMap()
    return chips.associate { chip ->
        val displayLabel = if (chip.label.length > THREAD_REF_MAX_LABEL_CHARS) {
            chip.label.take(THREAD_REF_MAX_LABEL_CHARS - 1) + "…"
        } else {
            chip.label
        }
        chip.id to InlineTextContent(
            placeholder = Placeholder(
                width = estimateChipWidthEm(displayLabel).em,
                height = 1.45.em,
                placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
            ),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier
                    .background(colors.groupedCard, RoundedCornerShape(THREAD_REF_CHIP_RADIUS))
                    .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(THREAD_REF_CHIP_RADIUS))
                    .padding(horizontal = 6.dp, vertical = 2.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Forum,
                    contentDescription = stringResource(R.string.b23t_thread_reference),
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(12.dp),
                )
                Text(
                    text = displayLabel,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

internal fun estimateChipWidthEm(label: String): Float {
    var textEm = 0f
    for (ch in label) {
        textEm += when {
            ch.code >= 0x1100 -> 0.95f
            ch in "ilI1.,|:;!'` " -> 0.38f
            ch in "mwMW@#" -> 0.80f
            else -> 0.56f
        }
    }
    return min(16.5f, 2.4f + textEm)
}
