package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.rpc.ComposerPromptSuggestion
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val PROMPT_SUGGESTION_CHIP_HEIGHT = 32.dp

/**
 * Neutral 32dp quick-reply prompt suggestion pill anchored directly above the composer capsule,
 * mirroring RN `ThreadPromptSuggestionChip.tsx:22-72` (tactile monochrome, fill-only on tap,
 * dismissible per `sourceRunId`).
 */
@Composable
internal fun ComposerPromptSuggestionChip(
    suggestion: ComposerPromptSuggestion,
    onFill: (String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(bottom = 6.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        Surface(
            shape = RoundedCornerShape(percent = 50),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .height(PROMPT_SUGGESTION_CHIP_HEIGHT)
                .widthIn(max = 360.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    modifier = Modifier
                        .weight(1f, fill = false)
                        .height(PROMPT_SUGGESTION_CHIP_HEIGHT)
                        .clickable(role = Role.Button) { onFill(suggestion.text) }
                        .padding(start = 12.dp, end = 4.dp)
                        .describedAs(stringResource(R.string.label_use_suggestion, suggestion.text)),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    Text(
                        text = suggestion.text,
                        color = colors.foregroundMuted,
                        fontSize = 13.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Box(
                    modifier = Modifier
                        .size(PROMPT_SUGGESTION_CHIP_HEIGHT)
                        .clip(CircleShape)
                        .clickable(role = Role.Button, onClick = onDismiss)
                        .describedAs(stringResource(R.string.label_dismiss_suggestions)),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(13.dp),
                    )
                }
            }
        }
    }
}
