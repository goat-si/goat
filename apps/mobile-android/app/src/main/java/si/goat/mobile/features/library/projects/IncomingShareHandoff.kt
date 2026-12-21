package si.goat.mobile.features.library.projects

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.designsystem.theme.GoatTheme
import java.util.UUID

/**
 * Process-scoped inbox for Android `ACTION_SEND` / `ACTION_SEND_MULTIPLE` share intents (`S1-03` / `P1-20`).
 * Populated by [si.goat.mobile.app.MainActivity] and observed by [LiveGoatCoreClient] and [IncomingShareHandoff].
 */
object IncomingShareIntentInbox {
    private val _pending = MutableStateFlow<List<IncomingShareDraft>>(emptyList())
    val pendingFlow: StateFlow<List<IncomingShareDraft>> = _pending.asStateFlow()

    fun pending(): List<IncomingShareDraft> = _pending.value

    fun consume(id: String) {
        _pending.update { list -> list.filterNot { it.id == id } }
    }

    fun clear() {
        _pending.value = emptyList()
    }

    fun ingestIntent(
        context: Context,
        intent: Intent?,
        nowMs: Long = System.currentTimeMillis(),
    ): IncomingShareDraft? {
        if (intent == null) return null
        val action = intent.action ?: return null
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return null

        val subject = intent.getStringExtra(Intent.EXTRA_SUBJECT)?.trim().orEmpty()
        val extraText = intent.getStringExtra(Intent.EXTRA_TEXT)?.trim().orEmpty()
        val combinedText = when {
            subject.isNotEmpty() && extraText.isNotEmpty() && !extraText.contains(subject) -> "$subject\n$extraText"
            extraText.isNotEmpty() -> extraText
            else -> subject
        }

        val uris = ArrayList<Uri>()
        if (action == Intent.ACTION_SEND) {
            extractParcelableUri(intent, Intent.EXTRA_STREAM)?.let(uris::add)
        } else {
            extractParcelableUriList(intent, Intent.EXTRA_STREAM).forEach(uris::add)
        }
        val clip = intent.clipData
        if (uris.isEmpty() && clip != null) {
            for (i in 0 until clip.itemCount) {
                clip.getItemAt(i)?.uri?.let(uris::add)
            }
        }

        val attachments = uris.distinct()
            .filter { isAllowedIncomingShareUri(context, it) }
            .map { uri ->
                val mime = intent.type?.takeIf { it != "*/*" && it.isNotBlank() }
                    ?: runCatching { context.contentResolver.getType(uri) }.getOrNull()
                val (name, size) = queryUriNameAndSize(context, uri)
                IncomingShareAttachment(
                    uri = uri.toString(),
                    name = name,
                    mimeType = mime,
                    sizeBytes = size,
                )
            }
        if (combinedText.isEmpty() && attachments.isEmpty()) return null

        val draft = IncomingShareDraft(
            id = "share-${UUID.randomUUID()}",
            createdAtMs = nowMs,
            text = combinedText,
            attachments = attachments,
            warnings = emptyList(),
        )
        _pending.update { it + draft }
        return draft
    }

    /**
     * Security gate (`P1-2`): only external `content://` URIs are accepted from exported share
     * intents. Rejects `file://` and any URI targeting this app's own FileProvider/package
     * authorities so local apps cannot exfiltrate GOAT's private files or databases.
     */
    internal fun isAllowedIncomingShareUri(context: Context, uri: Uri): Boolean {
        if (!uri.scheme.equals("content", ignoreCase = true)) return false
        val authority = uri.authority?.trim().orEmpty()
        if (authority.isEmpty()) return false
        val pkg = context.packageName.trim()
        if (pkg.isNotEmpty() &&
            (authority.equals(pkg, ignoreCase = true) ||
                authority.equals("$pkg.fileprovider", ignoreCase = true) ||
                authority.startsWith("$pkg.", ignoreCase = true))
        ) {
            return false
        }
        return true
    }

    @Suppress("DEPRECATION")
    private fun extractParcelableUri(intent: Intent, key: String): Uri? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(key, Uri::class.java)
        } else {
            intent.getParcelableExtra(key)
        }

    @Suppress("DEPRECATION")
    private fun extractParcelableUriList(intent: Intent, key: String): List<Uri> =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayListExtra(key, Uri::class.java).orEmpty()
        } else {
            intent.getParcelableArrayListExtra<Uri>(key).orEmpty()
        }

    private fun queryUriNameAndSize(context: Context, uri: Uri): Pair<String, Long> {
        var displayName: String? = null
        var sizeBytes = 0L
        runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (nameIdx >= 0) displayName = cursor.getString(nameIdx)?.trim()?.takeIf { it.isNotEmpty() }
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) sizeBytes = cursor.getLong(sizeIdx).coerceAtLeast(0L)
                }
            }
        }
        val fallbackName = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() } ?: "shared-file"
        return (displayName ?: fallbackName) to sizeBytes
    }
}

/**
 * Mount at the navigation root. apps/mobile/src/Stack.tsx:548-562 and
 * apps/mobile/src/features/sharing/IncomingShareProvider.tsx:78-91,105-119.
 * The draft reads pendingShare directly while open and consumes it after saving.
 */
@Composable
fun IncomingShareHandoff(
    viewModel: CloudAndProjectsViewModel,
    draftOpen: Boolean,
    onNewTaskDraft: (IncomingShareDraft) -> Unit,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { viewModel.loadShares() }
    LaunchedEffect(viewModel, draftOpen, state.pendingShare?.id) {
        viewModel.handOffShare(draftOpen, onNewTaskDraft)
    }
    val message = state.shareImportError ?: return
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = viewModel::dismissShareError,
        containerColor = colors.card,
        title = {
            Text("Could not import shared content", color = colors.foreground, style = MaterialTheme.typography.titleMedium)
        },
        text = { Text(message, color = colors.foreground, style = MaterialTheme.typography.bodyMedium) },
        dismissButton = {
            TextButton(onClick = viewModel::dismissShareError, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(stringResource(R.string.action_dismiss), color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
            }
        },
        confirmButton = {
            TextButton(onClick = viewModel::retryShareImport, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(stringResource(R.string.action_retry), color = colors.foreground, style = MaterialTheme.typography.labelMedium)
            }
        },
    )
}
