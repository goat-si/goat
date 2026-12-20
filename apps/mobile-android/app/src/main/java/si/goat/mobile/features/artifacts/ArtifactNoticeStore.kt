package si.goat.mobile.features.artifacts

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private const val ARTIFACT_NOTICE_DURATION_MS = 4_000L

/**
 * Shared notice store mirroring RN `artifactNoticeStore.ts`, used e.g. when deleting an artifact
 * navigates back and surfaces `"Artifact deleted"` over the list.
 */
object ArtifactNoticeStore {
    private val _message = MutableStateFlow<String?>(null)
    val message: StateFlow<String?> = _message.asStateFlow()

    fun setNotice(message: String?) {
        _message.value = message
    }

    fun clear() {
        _message.value = null
    }
}

/**
 * Floating notice mirroring RN `ArtifactNotice.tsx`: drawn once over every workspace screen (RN mounts it in
 * `AdaptiveWorkspaceLayout`, Stack.tsx:587, here `WorkspaceShell`), 96dp above the bottom with 16dp side
 * margins (`absolute bottom-24 left-4 right-4`), and cleared after 4 seconds or by its close button.
 */
@Composable
fun ArtifactNoticeOverlay(modifier: Modifier = Modifier) {
    val message by ArtifactNoticeStore.message.collectAsStateWithLifecycle()
    val current = message ?: return
    val colors = GoatTheme.colors

    LaunchedEffect(current) {
        delay(ARTIFACT_NOTICE_DURATION_MS)
        if (ArtifactNoticeStore.message.value == current) {
            ArtifactNoticeStore.clear()
        }
    }

    Box(
        modifier = modifier
            .fillMaxWidth()
            .padding(start = 16.dp, end = 16.dp, bottom = 96.dp)
            .semantics { liveRegion = LiveRegionMode.Polite },
        contentAlignment = Alignment.BottomCenter,
    ) {
        Surface(
            // RN MOBILE_SHAPE.toast (designTokens.ts:7) on Android.
            shape = RoundedCornerShape(26.dp),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Row(
                modifier = Modifier.padding(start = 16.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = current,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                IconButton(
                    onClick = { ArtifactNoticeStore.clear() },
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Close,
                        contentDescription = stringResource(R.string.artifacts_dismiss_notice_a11y),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }
    }
}
