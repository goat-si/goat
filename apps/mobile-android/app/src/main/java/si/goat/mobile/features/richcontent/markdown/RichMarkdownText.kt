package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.designsystem.theme.LocalGoatMarks
import si.goat.mobile.features.richcontent.RichContentWebLinks
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.marks.InlineMark
import si.goat.mobile.features.richcontent.marks.describeInlineMarks
import si.goat.mobile.features.richcontent.marks.drawInlineMarks
import si.goat.mobile.features.richcontent.math.INLINE_MATH_ID_PREFIX
import si.goat.mobile.features.richcontent.math.NativeMathBlock
import si.goat.mobile.features.richcontent.selection.LinkPress
import si.goat.mobile.features.richcontent.selection.MessageSelectionContainer
import si.goat.mobile.features.richcontent.selection.SelectionBlock
import si.goat.mobile.features.richcontent.selection.asSelectionBlock
import si.goat.mobile.features.richcontent.selection.watchLinkPress
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.open

/** The enclosing [RichMarkdownDocument]'s math setting; null outside one, where [MarkdownText] reads the scope. */
internal val LocalDocumentMathRendering = staticCompositionLocalOf<Boolean?> { null }

/**
 * Inline Markdown with clickable links: web links open the browser, app links open their route,
 * and workspace file links open [si.goat.mobile.navigation.GoatRoute.ThreadFile] only when
 * `navigator.canOpen(GoatRouteName.ThreadFile)` and the enclosing [RichContentScope] has a thread.
 *
 * [inline] is [text] as the document parse read it. When it is there it is drawn, and [text] is not parsed again.
 */
@Composable
internal fun MarkdownText(
    text: String,
    style: TextStyle,
    modifier: Modifier = Modifier,
    tableCell: Boolean = false,
    inline: RustRichMarkdownText? = null,
    block: SelectionBlock = SelectionBlock.Paragraph,
) {
    val colors = GoatTheme.colors
    val marks = LocalGoatMarks.current
    val markLook = remember(marks, colors) { { mark: InlineMark -> marks.look(mark, colors) } }
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val scope = LocalRichContentScope.current
    val allowFileLinks = canOpenMarkdownFileLinks(navigator, scope)
    val mathEnabled = LocalDocumentMathRendering.current ?: scope?.mathRenderingEnabled ?: true
    var unavailableThread by remember { mutableStateOf<ThreadLinkTarget?>(null) }
    val lookups = rememberCoroutineScope()
    val linkPress = remember { LinkPress() }
    val annotated = remember(text, inline, colors, markLook, allowFileLinks, navigator, scope, mathEnabled, tableCell, block) {
        val inlineColors = InlineMarkdownColors(colors.link, colors.foreground, colors.groupedCard, markLook)
        val canOpenThreadLink = { threadId: String -> navigator.canOpenThreadLink(threadId, scope?.environmentId) }
        val parsed = if (inline != null) {
            RustRichMarkdownBridge.richTextToAnnotatedString(
                richText = inline,
                colors = inlineColors,
                allowFileLinks = allowFileLinks,
                canOpenAppLink = navigator::canOpenLink,
                canOpenThreadLink = canOpenThreadLink,
                mathEnabled = mathEnabled,
            )
        } else {
            inlineMarkdown(
                text = text,
                colors = inlineColors,
                allowFileLinks = allowFileLinks,
                canOpenAppLink = navigator::canOpenLink,
                canOpenThreadLink = canOpenThreadLink,
                mathEnabled = mathEnabled,
            )
        }
        withClickableLinks(if (tableCell) MarkdownTableLineBreaks.apply(parsed) else parsed) { href ->
            if (!linkPress.wasHeld) openMarkdownLink(context, navigator, scope, href, lookups) { target -> unavailableThread = target }
        }.asSelectionBlock(block)
    }
    val hasLinks = remember(annotated) { annotated.hasLinkAnnotations(0, annotated.length) }
    val content: @Composable (Modifier) -> Unit = { contentModifier ->
        InlineMarkdownText(annotated, style, markLook, if (hasLinks) contentModifier.watchLinkPress(linkPress) else contentModifier)
    }
    if (LocalInsideSelectionContainer.current) {
        content(modifier)
    } else {
        MessageSelectionContainer(modifier) { content(Modifier) }
    }
    unavailableThread?.let { target ->
        // RN onMarkdownLinkPress (useThreadFeedMarkdown.tsx:183-189): a link that resolves to no single thread opens nothing.
        AlertDialog(
            onDismissRequest = { unavailableThread = null },
            title = { Text(stringResource(R.string.rich_thread_link_unavailable_title)) },
            text = {
                Text(
                    stringResource(
                        if (target == ThreadLinkTarget.Ambiguous) R.string.rich_thread_link_ambiguous else R.string.rich_thread_link_unplaced,
                    ),
                )
            },
            confirmButton = {
                TextButton(onClick = { unavailableThread = null }) { Text(stringResource(R.string.action_ok)) }
            },
        )
    }
}

/** Styled inline text. A line grows for a tall formula, and a formula wider than the text gets a scrolling line of its own. */
@Composable
private fun InlineMarkdownText(annotated: AnnotatedString, style: TextStyle, markLook: (InlineMark) -> GoatMarkTheme.Look?, modifier: Modifier) {
    val inlineContent = rememberRichMarkdownInlineContent(annotated, style, GoatTheme.colors)
    val hasMath = remember(annotated) { annotated.hasStringAnnotations(INLINE_MATH_TAG, 0, annotated.length) }
    if (!hasMath) {
        MarkedText(annotated, style, inlineContent, markLook, modifier)
        return
    }
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer()
    val screenWidth = with(density) { LocalConfiguration.current.screenWidthDp.dp.roundToPx() }
    val maxWidth = remember { mutableIntStateOf(screenWidth) }
    val pieces = remember(annotated, inlineContent, maxWidth.intValue, density) {
        splitWideFormulas(annotated, maxWidth.intValue) { tex ->
            inlineContent[INLINE_MATH_ID_PREFIX + tex]?.let { with(density) { it.placeholder.width.toPx() } } ?: 0f
        } ?: listOf(MathFlowPiece.Prose(annotated))
    }
    val prose: @Composable (AnnotatedString, Modifier) -> Unit = { text, textModifier ->
        val expanding = remember(text, style, inlineContent, measurer, density) {
            expandLinesForTallFormulas(text, style, inlineContent, measurer, density)
        }
        MarkedText(expanding.text, expanding.style, inlineContent, markLook, textModifier)
    }
    val only = pieces.singleOrNull()
    if (only is MathFlowPiece.Prose) {
        prose(only.text, modifier.recordMaxWidth(maxWidth))
        return
    }
    Column(modifier.recordMaxWidth(maxWidth), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        pieces.forEach { piece ->
            when (piece) {
                is MathFlowPiece.Prose -> prose(piece.text, Modifier)
                is MathFlowPiece.WideFormula -> NativeMathBlock(tex = piece.tex)
            }
        }
    }
}

/** Text with its marks drawn behind it. */
@Composable
private fun MarkedText(
    text: AnnotatedString,
    style: TextStyle,
    inlineContent: Map<String, InlineTextContent>,
    markLook: (InlineMark) -> GoatMarkTheme.Look?,
    modifier: Modifier,
) {
    val layout = remember { mutableStateOf<TextLayoutResult?>(null) }
    Text(
        text,
        style = style,
        inlineContent = inlineContent,
        onTextLayout = { layout.value = it },
        modifier = modifier.describeInlineMarks(text).drawInlineMarks(text, markLook) { layout.value },
    )
}

internal fun canOpenMarkdownFileLinks(navigator: GoatNavigator, scope: RichContentScope?): Boolean =
    navigator.canOpen(GoatRouteName.ThreadFile) &&
        scope != null &&
        scope.environmentId.isNotBlank() &&
        !scope.threadId.isNullOrBlank()

/**
 * An empty piece is left out. Compose keeps an icon or chip that starts where such a piece is as one of no width, never lays it out, and
 * then the whole screen fails to draw.
 */
private fun withClickableLinks(text: AnnotatedString, onClick: (String) -> Unit): AnnotatedString {
    val links = text.getStringAnnotations(LINK_TAG, 0, text.length)
    if (links.isEmpty()) return text
    return AnnotatedString.Builder().apply {
        var cursor = 0
        links.forEach { link ->
            if (link.start < cursor || link.start == link.end) return@forEach
            if (cursor < link.start) append(text.subSequence(cursor, link.start))
            withLink(LinkAnnotation.Clickable(link.item) { onClick(link.item) }) {
                append(text.subSequence(link.start, link.end))
            }
            cursor = link.end
        }
        if (cursor < text.length) append(text.subSequence(cursor, text.length))
    }.toAnnotatedString()
}

private fun openMarkdownLink(
    context: android.content.Context,
    navigator: GoatNavigator,
    scope: RichContentScope?,
    href: String,
    lookups: CoroutineScope,
    onThreadUnavailable: (ThreadLinkTarget) -> Unit,
) {
    if (RichContentWebLinks.isWeb(href)) {
        val openInApp = scope?.onOpenWebLink ?: { url -> ForgeLinks.open(navigator, scope, url) }
        if (!openInApp(href)) RichContentWebLinks.openBrowserOrSay(context, href)
        return
    }
    openInAppMarkdownLink(navigator, scope, href, lookups, onThreadUnavailable)
}

/**
 * Opens a link that stays in the app. A thread link resolves as RN's `resolveMobileThreadLink` does against the
 * threads the phone holds ([resolveThreadLink]) and selects that thread, or reports an ambiguous or unplaced target
 * to [onThreadUnavailable] and opens nothing (N10-201). An app link opens its route, a workspace file link the file
 * viewer. False when nothing here opened.
 */
internal fun openInAppMarkdownLink(
    navigator: GoatNavigator,
    scope: RichContentScope?,
    href: String,
    /** Where a search for a shortened file name runs. Without one the path opens as written. */
    lookups: CoroutineScope? = null,
    onThreadUnavailable: (ThreadLinkTarget) -> Unit,
): Boolean {
    val threadId = parseThreadLinkHref(href)
    if (threadId != null) {
        if (scope == null || !navigator.canOpenThreadLink(threadId, scope.environmentId)) return false
        val target = resolveThreadLink(
            environmentId = scope.environmentId,
            threadId = threadId,
            contextThreadId = scope.threadId,
            refs = scope.host.heldThreadRefs(),
            placeTurnThread = scope.placeTurnThread,
            codexThreads = scope.host::threadsOnCodexSession,
        )
        if (target !is ThreadLinkTarget.Thread) {
            onThreadUnavailable(target)
            return false
        }
        return navigator.openLinkedThread(threadLinkRoute(target.ref.threadId, target.ref.environmentId))
    }
    parseArtifactLinkHref(href)?.let { return navigator.openArtifactLink(it, scope?.environmentId) }
    val appLink = messageAppLink(href)
    if (appLink != null) {
        if (!navigator.canOpenLink(appLink)) return false
        val thread = (appLink as? GoatDeepLink.Detail)?.route as? GoatRoute.Thread
        return if (thread != null) navigator.openLinkedThread(thread) else navigator.open(appLink)
    }
    if (ForgeLinks.open(navigator, scope, href)) return true
    if (scope != null && canOpenMarkdownFileLinks(navigator, scope)) return MarkdownFileTargets.open(navigator, scope, href, lookups)
    return false
}
