package si.goat.mobile.features.threads

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material.icons.outlined.SmartToy
import androidx.compose.material.icons.rounded.SubdirectoryArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme

private val CHILD_KIND_BADGE_SHAPE = RoundedCornerShape(6.dp)

/** Icon language shared across Threads List, Agents/Children Sheet, and Inline TurnThreadCards. */
fun threadChildKindIcon(kind: ThreadChildKind): ImageVector = when (kind) {
    ThreadChildKind.SUBAGENT -> Icons.Outlined.SmartToy
    ThreadChildKind.SUBTHREAD -> Icons.Rounded.SubdirectoryArrowRight
    ThreadChildKind.SIDE_CHAT -> Icons.Outlined.Forum
}

/** String resource for the compact badge label (EN + KO). */
fun threadChildKindLabelRes(kind: ThreadChildKind): Int = when (kind) {
    ThreadChildKind.SUBAGENT -> R.string.thread_child_kind_subagent
    ThreadChildKind.SUBTHREAD -> R.string.thread_child_kind_subthread
    ThreadChildKind.SIDE_CHAT -> R.string.thread_child_kind_side_chat
}

/**
 * Compact, WCAG AA verified semantic pill distinguishing **Subagent** (서브에이전트) from
 * **Subthread** (하위 스레드) and **Side chat** (사이드 챗).
 *
 * Uses one consistent icon + tint + label language across all three mobile surfaces:
 * 1. Threads List expanded child rows (`ThreadsRowMetaComponents.kt`)
 * 2. Thread Detail Agents / Children sheet (`ThreadAgentsSheet.kt`)
 * 3. Thread Detail inline child/launch cards (`TurnThreadCardsView.kt`, `ThreadWorkLogRows.kt`, `ThreadSubagentGroupView.kt`)
 */
@Composable
fun ThreadChildKindBadge(
    kind: ThreadChildKind,
    modifier: Modifier = Modifier,
    colors: GoatColorTokens = GoatTheme.colors,
) {
    val palette = resolveThreadChildKindBadgeColors(kind, colors)
    val label = stringResource(threadChildKindLabelRes(kind))
    Row(
        modifier = modifier
            .clip(CHILD_KIND_BADGE_SHAPE)
            .background(palette.container, CHILD_KIND_BADGE_SHAPE)
            .border(BorderStroke(0.5.dp, palette.border), CHILD_KIND_BADGE_SHAPE)
            .padding(horizontal = 6.dp, vertical = 2.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = label
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Icon(
            imageVector = threadChildKindIcon(kind),
            contentDescription = null,
            tint = palette.foreground,
            modifier = Modifier.size(12.dp),
        )
        Text(
            text = label,
            fontSize = 12.sp,
            lineHeight = 17.sp,
            fontWeight = FontWeight.SemiBold,
            color = palette.foreground,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * Quiet monochrome read-only cue for provider-native subagents that run on their own and cannot
 * take messages (mirrors RN `ProviderSubagentBar.tsx` & `NativeChildWorkSheet.tsx:48`).
 */
@Composable
fun ProviderNativeReadOnlyBadge(
    modifier: Modifier = Modifier,
    colors: GoatColorTokens = GoatTheme.colors,
) {
    val label = stringResource(R.string.thread_child_kind_read_only)
    Row(
        modifier = modifier
            .clip(CHILD_KIND_BADGE_SHAPE)
            .background(colors.groupedCard, CHILD_KIND_BADGE_SHAPE)
            .border(BorderStroke(0.5.dp, colors.border), CHILD_KIND_BADGE_SHAPE)
            .padding(horizontal = 6.dp, vertical = 2.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = label
            },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = label,
            fontSize = 12.sp,
            lineHeight = 17.sp,
            fontWeight = FontWeight.SemiBold,
            color = colors.foregroundMuted,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
