package si.goat.mobile.features.richcontent

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.artifacts.artifactViewerRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * RN `TurnArtifactCards` + `ArtifactChip` (turnArtifactCards.tsx:9-16, TurnArtifactChip.tsx:10-25): one
 * bordered chip per artifact a finished turn created or updated, under the reply. A chip reads the
 * title (else "Artifact") and opens the artifact viewer at that version. Hidden when the viewer route
 * is not registered.
 */
@Composable
fun TurnArtifactChips(targets: List<TurnArtifactTarget>, modifier: Modifier = Modifier) {
    val scope = LocalRichContentScope.current ?: return
    val navigator = LocalGoatNavigator.current
    if (targets.isEmpty() || !navigator.canOpen(GoatRouteName.ArtifactViewer)) return
    val colors = GoatTheme.colors
    val defaultTitle = stringResource(R.string.artifacts_default_title)
    Column(modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        targets.forEach { target ->
            val title = target.title ?: defaultTitle
            val openA11y = stringResource(R.string.action_open_named, title)
            Surface(
                onClick = {
                    navigator.navigate(
                        artifactViewerRoute(
                            environmentId = scope.environmentId,
                            machineLabel = scope.machineLabel,
                            artifactId = target.artifactId,
                            version = target.version,
                        ),
                    )
                },
                shape = RoundedCornerShape(12.dp),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics {
                        contentDescription = openA11y
                        role = Role.Button
                    },
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 12.dp),
                )
            }
        }
    }
}

/**
 * The chips of every finished reply in a thread, keyed by feed item id, read once per thread from the host
 * (`GoatRichContentHost.loadTurnArtifacts`) and again whenever [refreshKey] changes (pass the feed's item
 * count or last item id, so a turn that just finished gets its chips). The feed (lane A3) calls it once and
 * passes each reply's list to [TurnArtifactChips]. Empty while loading or when the host has none.
 */
@Composable
fun rememberTurnArtifacts(refreshKey: Any? = null): Map<String, List<TurnArtifactTarget>> {
    val scope = LocalRichContentScope.current ?: return emptyMap()
    val threadId = scope.threadId ?: return emptyMap()
    var targets by remember(scope.environmentId, threadId) { mutableStateOf<Map<String, List<TurnArtifactTarget>>>(emptyMap()) }
    LaunchedEffect(scope.host, scope.environmentId, threadId, refreshKey) {
        val result = scope.host.loadTurnArtifacts(scope.environmentId, threadId)
        if (result is HostCallResult.Success) targets = result.value
    }
    return targets
}
