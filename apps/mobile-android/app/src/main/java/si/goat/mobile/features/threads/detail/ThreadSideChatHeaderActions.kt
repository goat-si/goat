package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.icon

/**
 * Variable-width budget for the Side Chat header's `✓ 끝내기` (`Done`) control, 1:1 with iOS `ThreadSideChatHeaderBudget`:
 * renders icon + label on normal phone widths (`>= 375dp`) and `fontScale < 1.25f`, collapsing cleanly to icon-only `✓`
 * (`48dp` hit target + full accessibility label) so the title never clips.
 */
internal object ThreadSideChatHeaderBudget {
    const val LABELED_MIN_WIDTH_DP: Float = 375f
    const val LABELED_MAX_FONT_SCALE: Float = 1.25f

    fun showsLabeledFinish(widthDp: Float, fontScale: Float): Boolean =
        widthDp >= LABELED_MIN_WIDTH_DP && fontScale < LABELED_MAX_FONT_SCALE
}

@Composable
internal fun SideChatFinishHeaderAction(
    showLabel: Boolean,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val a11yLabel = stringResource(R.string.secondary_ux_side_chat_finish_a11y)
    Row(
        modifier = modifier
            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .clip(RoundedCornerShape(10.dp))
            .semantics(mergeDescendants = true) { contentDescription = a11yLabel }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = if (showLabel) 10.dp else 0.dp)
            .testTag("side_chat_finish_archive"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
    ) {
        Icon(
            imageVector = Icons.Rounded.Check,
            contentDescription = null,
            tint = colors.icon,
            modifier = Modifier.size(18.dp),
        )
        if (showLabel) {
            Text(
                text = stringResource(R.string.secondary_ux_side_chat_done),
                fontSize = 13.sp,
                lineHeight = 18.sp,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                maxLines = 1,
            )
        }
    }
}
