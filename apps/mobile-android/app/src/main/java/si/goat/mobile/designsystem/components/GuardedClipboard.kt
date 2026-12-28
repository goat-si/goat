package si.goat.mobile.designsystem.components

import android.widget.Toast
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.ClipboardManager
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import si.goat.mobile.R

/**
 * The clipboard for text that can be as long as a file. Android throws when a text does not fit one binder call (about 1 MB); here
 * the person reads that nothing was copied and the app goes on.
 */
@Composable
internal fun rememberGuardedClipboard(): ClipboardManager {
    val system = LocalClipboardManager.current
    val context = LocalContext.current
    return remember(system, context) {
        object : ClipboardManager by system {
            override fun setText(annotatedString: AnnotatedString) {
                runCatching { system.setText(annotatedString) }
                    .onFailure { Toast.makeText(context, R.string.artifacts_copy_failed, Toast.LENGTH_LONG).show() }
            }
        }
    }
}

/** Selections and text fields in [content] copy to the [rememberGuardedClipboard]. */
@Composable
internal fun GuardedClipboard(content: @Composable () -> Unit) =
    CompositionLocalProvider(LocalClipboardManager provides rememberGuardedClipboard(), content = content)
