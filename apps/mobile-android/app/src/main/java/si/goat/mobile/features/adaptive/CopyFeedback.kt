package si.goat.mobile.features.adaptive

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** The result of a Ctrl+Shift+C copy; [id] tells two copies of the same value apart. */
internal data class CopyFeedback(val copied: Boolean, val pullRequest: Boolean, val value: String, val id: Long)

/** RN COPY_FEEDBACK_DISMISS_MS (HardwareKeyboardCommandProvider.tsx:47). */
private const val COPY_FEEDBACK_DISMISS_MS = 3_000L

/**
 * RN's keyboard-copy toast (GitActionProgressOverlay with copyTarget.successTitle or failureTitle and the copied
 * value, HardwareKeyboardCommandProvider.tsx:175-199): under the header, 12dp from the sides, gone after 3 seconds.
 */
@Composable
internal fun CopyFeedbackToast(feedback: CopyFeedback?, onDismiss: () -> Unit) {
    if (feedback == null) return
    LaunchedEffect(feedback.id) {
        delay(COPY_FEEDBACK_DISMISS_MS)
        onDismiss()
    }
    val colors = GoatTheme.colors
    Box(
        Modifier
            .fillMaxWidth()
            .windowInsetsPadding(WindowInsets.statusBars)
            .padding(top = GoatTokens.HeaderRowHeight + 8.dp, start = 12.dp, end = 12.dp),
        contentAlignment = Alignment.TopCenter,
    ) {
        Surface(
            shape = RoundedCornerShape(16.dp),
            color = colors.card,
            shadowElevation = 6.dp,
            modifier = Modifier.widthIn(max = 560.dp).fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
        ) {
            Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
                val title = when {
                    feedback.pullRequest && feedback.copied -> R.string.adaptive_copy_pr_success
                    feedback.pullRequest -> R.string.adaptive_copy_pr_failure
                    feedback.copied -> R.string.adaptive_copy_thread_success
                    else -> R.string.adaptive_copy_thread_failure
                }
                Text(
                    text = stringResource(title),
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = if (feedback.copied) colors.foreground else colors.danger,
                )
                Text(
                    text = if (feedback.copied) feedback.value else stringResource(R.string.adaptive_copy_try_again),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
