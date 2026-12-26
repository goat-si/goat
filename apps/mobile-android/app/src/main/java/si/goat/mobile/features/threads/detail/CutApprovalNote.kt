package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme

/** Says that a request may be shown only in part, which is why it cannot be allowed. [load] reads all of it, and is null when nothing can. */
@Composable
internal fun CutApprovalNote(requestId: String, load: (suspend () -> Boolean)?) {
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    var isLoading by remember(requestId) { mutableStateOf(false) }
    var hasFailed by remember(requestId) { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(stringResource(R.string.b34_approval_cut), style = PendingBodyStyle, color = colors.warning)
        if (hasFailed) {
            Text(
                stringResource(R.string.b34_approval_load_failed), style = PendingBodyStyle, color = colors.danger,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        if (load != null) {
            PendingActionButton(label = stringResource(R.string.b34_approval_load), primary = true, enabled = !isLoading, maxLines = 2, onClick = {
                isLoading = true
                hasFailed = false
                scope.launch {
                    try { hasFailed = !load() } finally { isLoading = false }
                }
            })
        }
    }
}
