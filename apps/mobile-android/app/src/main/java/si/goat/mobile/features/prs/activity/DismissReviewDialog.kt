package si.goat.mobile.features.prs.activity

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.prs.detail.PullRequestForgeActionStrings
import si.goat.mobile.features.prs.detail.forgeLocale

/** Asks for the reason the forge shows with a dismissed review; it refuses one without a reason. */
@Composable
internal fun DismissReviewDialog(author: String, onConfirm: (String) -> Unit, onDismiss: () -> Unit) {
    val locale = forgeLocale()
    val colors = GoatTheme.colors
    var reason by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = {
            Text(
                PullRequestForgeActionStrings.dismissReviewTitle(author, locale),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
        },
        text = {
            OutlinedTextField(
                value = reason,
                onValueChange = { reason = it.take(1024) },
                label = { Text(PullRequestForgeActionStrings.dismissReason(locale)) },
                maxLines = 4,
                modifier = Modifier.fillMaxWidth(),
            )
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), color = colors.foregroundMuted) }
        },
        confirmButton = {
            TextButton(onClick = { onConfirm(reason) }, enabled = reason.isNotBlank()) {
                Text(PullRequestForgeActionStrings.dismissReview(locale), color = if (reason.isBlank()) colors.foregroundMuted else colors.danger)
            }
        },
    )
}
