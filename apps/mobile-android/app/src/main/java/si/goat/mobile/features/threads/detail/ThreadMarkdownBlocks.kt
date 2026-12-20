package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBridge
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.min

internal val CODE_WELL_RADIUS = 10.dp
internal val THREAD_REF_CHIP_RADIUS = 6.dp
internal const val USER_BUBBLE_MAX_WIDTH_FRACTION = 0.85f
internal const val THREAD_REF_CHIP_KEY_PREFIX = "goat_thread_ref_"
internal const val THREAD_REF_MAX_LABEL_CHARS = 28

/**
 * Bounded LRU cache for parsed Markdown blocks so 120Hz LazyColumn recycling across 10+ history
 * pages hits memory in O(1) instead of re-parsing Markdown on scroll frames.
 */
internal object ThreadMarkdownBlockCache {
    private const val MAX_ENTRIES: Int = 256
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
            return parseThreadMarkdownBlocks(markdown)
        }
        synchronized(lock) {
            lru[markdown]?.let { return it }
        }
        val parsed = parseThreadMarkdownBlocks(markdown)
        synchronized(lock) {
            parseCount += 1L
            lru[markdown] = parsed
        }
        return parsed
    }

    private fun parseThreadMarkdownBlocks(markdown: String): List<MarkdownBlock> {
        val rustRichBlocks = RustRichMarkdownBridge.parseRichBlocksOrNull(
            markdown = markdown,
            baseOffset = 0,
            budgetedGenUiOffsets = emptySet(),
        )
        if (rustRichBlocks != null) {
            return buildList {
                rustRichBlocks.forEachIndexed { index, block ->
                    when (block) {
                        is RichBlock.Heading -> add(MarkdownBlock.Heading(block.text, block.level))
                        is RichBlock.Paragraph -> add(MarkdownBlock.Paragraph(block.text))
                        is RichBlock.ListBlock -> if (!block.ordered) {
                            block.items.forEach { add(MarkdownBlock.Bullet(it)) }
                        } else {
                            block.items.forEachIndexed { i, text -> add(MarkdownBlock.Paragraph("${block.start + i}. $text")) }
                        }
                        is RichBlock.Fence -> add(MarkdownBlock.CodeBlock(block.info.ifBlank { null }, block.code))
                        else -> {
                            val end = rustRichBlocks.getOrNull(index + 1)?.sourceOffset ?: markdown.length
                            val start = block.sourceOffset.coerceIn(0, markdown.length)
                            val clampedEnd = end.coerceIn(start, markdown.length)
                            val fallbackText = markdown.substring(start, clampedEnd).trimEnd()
                            if (fallbackText.isNotEmpty()) add(MarkdownBlock.Paragraph(fallbackText))
                        }
                    }
                }
            }
        }
        return parseMarkdownBlocks(markdown)
    }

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
                    val presentation = styleInlineMarkdownPresentation(block.text, onOpenThreadLink)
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
                    val presentation = styleInlineMarkdownPresentation(block.text, onOpenThreadLink)
                    val inlineContent = remember(presentation.threadChips, colors) {
                        threadRefInlineContent(presentation.threadChips, colors)
                    }
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = "•",
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foregroundMuted,
                        )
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
                    val presentation = styleInlineMarkdownPresentation(block.text, onOpenThreadLink)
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

@Composable
internal fun CodeBlockCard(
    language: String?,
    code: String,
    inCardContainer: Boolean,
    onCopy: () -> Unit,
) {
    val colors = GoatTheme.colors
    val label = language ?: "code"
    val innerContent: @Composable () -> Unit = {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 12.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
                var copied by remember { mutableStateOf(false) }
                LaunchedEffect(copied) {
                    if (copied) {
                        kotlinx.coroutines.delay(1_200)
                        copied = false
                    }
                }
                // A4 look row 21: the copy control is the shared chip ("Copy", then "Copied").
                si.goat.mobile.designsystem.components.GoatChip(
                    label = if (copied) "Copied" else "Copy",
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
                )
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Text(
                text = code,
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
        // Inside a bordered user bubble, use a borderless tonal well so we never stack box-in-box.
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
): InlineMarkdownPresentation {
    val colors = GoatTheme.colors
    return remember(raw, colors, onOpenThreadLink) {
        buildInlineMarkdownPresentation(
            raw = raw,
            colors = colors,
            onOpenThreadLink = onOpenThreadLink,
        )
    }
}

@Composable
internal fun styleInlineMarkdown(
    raw: String,
    onOpenThreadLink: ((String) -> Unit)? = null,
): AnnotatedString = styleInlineMarkdownPresentation(raw, onOpenThreadLink).annotated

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
        val estimatedWidthEm = estimateChipWidthEm(displayLabel)
        chip.id to InlineTextContent(
            placeholder = Placeholder(
                width = estimatedWidthEm.em,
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
                    contentDescription = "Thread reference",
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
