package si.goat.mobile.features.reviewdecisions

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.InternalComposeApi
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.currentComposer
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.DecisionInboxSummary
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Pure copy formatter for the Decisions inbox entry row.
 *
 * RN truth: apps/mobile/src/features/decisions/DecisionInboxRow.tsx:10-14.
 */
object DecisionInboxRowCopy {
    fun label(summary: DecisionInboxSummary): String? {
        if (summary.total <= 0) return null
        return if (summary.count > 0) {
            "${summary.count} decision${if (summary.count == 1) "" else "s"} waiting"
        } else {
            "${summary.total} with agents"
        }
    }
}

/**
 * Entry row opening the live Decisions queue when pending items exist.
 *
 * RN truth: apps/mobile/src/features/decisions/DecisionInboxRow.tsx:7-28.
 */
@Composable
fun DecisionInboxRow(
    summary: DecisionInboxSummary,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val label = DecisionInboxRowCopy.label(summary) ?: return
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics { contentDescription = label }
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Bold),
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Icon(
            imageVector = Icons.AutoMirrored.Outlined.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundTertiary,
            modifier = Modifier.size(18.dp),
        )
    }
}

/**
 * Mount-ready entry row for home/thread list (lane A2) and adaptive sidebar (lane A10).
 * Collects [GoatCoreClient.observeDecisionInboxSummary] and navigates to [GoatRoute.Decisions]
 * only when the Decisions destination is registered on the active [GoatNavigator].
 *
 * RN truth:
 * - apps/mobile/src/features/home/HomeScreen.tsx:885,942,1010 (workspace === null only)
 * - apps/mobile/src/features/home/HomeRouteScreen.tsx:419
 * - apps/mobile/src/features/threads/ThreadNavigationSidebar.tsx:775,840,854
 */
@Composable
fun DecisionInboxEntry(
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
) {
    val navigator = currentGoatNavigatorOrNull() ?: return
    if (!navigator.canOpen(GoatRouteName.Decisions)) return
    val summary by coreClient.observeDecisionInboxSummary().collectAsState()
    DecisionInboxRow(
        summary = summary,
        onClick = { navigator.navigate(GoatRoute.Decisions) },
        modifier = modifier,
    )
}

@OptIn(InternalComposeApi::class)
@Composable
private fun currentGoatNavigatorOrNull(): GoatNavigator? {
    val locals = currentComposer.currentCompositionLocalMap
    return runCatching { locals[LocalGoatNavigator] }.getOrNull()
}
