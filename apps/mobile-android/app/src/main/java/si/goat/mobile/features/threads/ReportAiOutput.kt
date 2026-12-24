package si.goat.mobile.features.threads

import android.content.Context
import android.widget.Toast
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.about.LegalDocumentUrl

/** Opens [url] in the browser, or says that no app can. */
internal fun openWebPage(context: Context, browser: UriHandler, url: String) {
    if (runCatching { browser.openUri(url) }.isFailure) Toast.makeText(context, R.string.b25_a4_link_failed, Toast.LENGTH_LONG).show()
}

/**
 * A way to report what an AI wrote. Says where the report goes and then opens the page with the contact address. The app
 * sends nothing itself, because no server takes such reports yet. Google Play's AI-Generated Content policy asks for a
 * report that does not leave the app, so this is a first step (docs/design/devlog/2026-12-24-android-b28-store-compliance.md).
 */
@Composable
internal fun ReportAiOutputDialog(onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val browser = LocalUriHandler.current
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = { Text(stringResource(R.string.b28_report_action), color = colors.foreground) },
        text = { Text(stringResource(R.string.b28_report_body), color = colors.foregroundMuted) },
        confirmButton = {
            TextButton(
                onClick = {
                    onDismiss()
                    openWebPage(context, browser, LegalDocumentUrl.LEGAL_URL)
                },
            ) { Text(stringResource(R.string.b28_report_open), color = colors.foreground) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel), color = colors.foregroundMuted) } },
    )
}
