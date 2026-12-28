package si.goat.mobile.features.richcontent.code

import si.goat.mobile.designsystem.components.CLIPBOARD_WHOLE_FILE
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.copyText
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.WrapText
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.markdown.LocalInsideSelectionContainer
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.selection.asSelectionBlock

private val CodePadding = 12.dp

/**
 * Syntax-highlighted reply code fence, porting RN `apps/mobile/src/native/HighlightedCodeBlock.tsx`
 * and `EnrichedMarkdownText.tsx`.
 *
 * - Frame header carries the normalized language label (empty when unlabeled) plus line-wrap
 *   toggle ("Wrap lines" / "Disable line wrap") and "Copy code" buttons.
 * - Text is selectable monospace with horizontal scroll when unwrapped.
 * - Syntax coloring runs only when [isFinal] is true and [fenceHighlightable] permits it
 *   (<= 16,000 characters and known language).
 */
@Composable
fun HighlightedCodeBlock(
    code: String,
    language: String?,
    modifier: Modifier = Modifier,
    isFinal: Boolean = true,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    // Settings > Appearance > Word break decides how a block starts. The button changes this block only.
    val wrapByDefault = LocalGoatTextAppearance.current.codeWordBreak
    var wrapped by remember(wrapByDefault) { mutableStateOf(wrapByDefault) }

    val label = remember(language) { displayLanguageName(language) }
    val highlightable = isFinal && fenceHighlightable(code, openCode = null)
    val cachedHighlighted = remember(code, language, colors.isDark, highlightable) {
        SyntaxHighlighter.cachedHighlightOrNull(
            code = code,
            language = language,
            isDark = colors.isDark,
            enabled = highlightable,
        )
    }
    val plainFallback = remember(code) { AnnotatedString(code) }
    var asyncHighlighted by remember(code, language, colors.isDark, highlightable) {
        mutableStateOf<AnnotatedString?>(null)
    }
    LaunchedEffect(code, language, colors.isDark, highlightable, cachedHighlighted) {
        if (cachedHighlighted != null) return@LaunchedEffect
        asyncHighlighted = SyntaxHighlighter.highlightAsync(
            code = code,
            language = language,
            isDark = colors.isDark,
            enabled = highlightable,
        )
    }
    val shown = cachedHighlighted ?: asyncHighlighted ?: plainFallback
    val highlighted = remember(shown) { shown.asSelectionBlock() }
    val insideSelection = LocalInsideSelectionContainer.current

    CodeBlockFrame(
        label = label,
        modifier = modifier,
        actions = {
            DisableSelection {
                CodeBlockHeaderActionButton(
                    icon = Icons.AutoMirrored.Outlined.WrapText,
                    label = stringResource(
                        if (wrapped) R.string.rich_code_disable_line_wrap else R.string.rich_code_wrap_lines,
                    ),
                    active = wrapped,
                    onClick = { wrapped = !wrapped },
                )
                CodeBlockHeaderButton(
                    icon = Icons.Outlined.ContentCopy,
                    label = stringResource(R.string.rich_code_copy),
                    onClick = {
                        // Also draws whole files.
                        if (context.copyText(context.getString(R.string.artifacts_kind_code), code, maxBytes = CLIPBOARD_WHOLE_FILE)) {
                            haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                        }
                    },
                )
            }
        },
    ) {
        val codeText = @Composable {
            if (insideSelection) {
                Text(
                    text = highlighted,
                    style = GoatTokens.MonoStyle.copy(color = colors.foreground),
                    softWrap = wrapped,
                    modifier = Modifier.padding(CodePadding),
                )
            } else {
                GoatSelectionContainer {
                    Text(
                        text = highlighted,
                        style = GoatTokens.MonoStyle.copy(color = colors.foreground),
                        softWrap = wrapped,
                        modifier = Modifier.padding(CodePadding),
                    )
                }
            }
        }
        if (wrapped) {
            Box(modifier = Modifier.fillMaxWidth()) {
                codeText()
            }
        } else {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
            ) {
                codeText()
            }
        }
    }
}
