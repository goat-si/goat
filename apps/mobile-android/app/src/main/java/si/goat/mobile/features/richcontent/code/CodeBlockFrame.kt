package si.goat.mobile.features.richcontent.code

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val CodeBlockCornerRadius = 8.dp
private val HeaderIconSize = 18.dp

/**
 * Shared frame for fenced code blocks and Mermaid diagrams, porting RN
 * `apps/mobile/src/native/CodeBlockFrame.tsx` with Recessed Precision tokens and 48dp Android
 * touch targets.
 */
@Composable
fun CodeBlockFrame(
    label: String,
    modifier: Modifier = Modifier,
    actions: @Composable RowScope.() -> Unit = {},
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(CodeBlockCornerRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(start = 12.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                if (label.isNotEmpty()) {
                    // The name of the language is not part of the message, so it is not copied with it.
                    DisableSelection {
                        Text(
                            text = label,
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                }
                Spacer(modifier = Modifier.weight(1f))
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(0.dp),
                    content = actions,
                )
            }
            HorizontalDivider(
                thickness = GoatTokens.BorderWidth,
                color = colors.foreground.copy(alpha = 0.2f),
            )
            content()
        }
    }
}

/**
 * Header icon button for [CodeBlockFrame], porting RN `CodeBlockHeaderButton`
 * (`CodeBlockFrame.tsx:52-78`). [label] is announced by TalkBack as the button's accessible name.
 */
@Composable
fun CodeBlockHeaderButton(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit,
) {
    CodeBlockHeaderActionButton(
        icon = icon,
        label = label,
        active = false,
        onClick = onClick,
    )
}

@Composable
internal fun CodeBlockHeaderActionButton(
    icon: ImageVector,
    label: String,
    active: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val tint = if (active) colors.foreground else colors.foregroundMuted
    val stateOnLabel = stringResource(R.string.common_state_on)
    Box(
        modifier = modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(8.dp))
            .clickable(
                role = Role.Button,
                onClickLabel = label,
                onClick = onClick,
            )
            .semantics {
                contentDescription = label
                role = Role.Button
                if (active) {
                    stateDescription = stateOnLabel
                }
            },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(HeaderIconSize),
        )
    }
}
