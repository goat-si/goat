package si.goat.mobile.features.richcontent.media

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.SaveAlt
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.files.writeDocument
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing

/** Test tag of a file card's save and share button. */
internal const val ATTACHMENT_TRANSFER_TAG = "attachment-transfer"

/** What a file card says instead of its type and size. */
internal enum class AttachmentTransferStatus(@StringRes val label: Int) {
    LOADING(R.string.b34_file_loading),
    FAILED(R.string.b34_file_failed),

    /** The computer no longer has the file, so trying again cannot help. */
    GONE(R.string.b34_file_gone),
}

/** Reads one attachment from its computer, then hands it to [deliver]. A failure can be tried again. */
internal class AttachmentTransfer(
    private val scope: CoroutineScope,
    private val load: suspend () -> HostCallResult<HostMediaPayload>,
    private val onShare: suspend (HostMediaPayload) -> Boolean,
    private val onSave: suspend (HostMediaPayload) -> Boolean,
) {
    var status by mutableStateOf<AttachmentTransferStatus?>(null)
        private set
    private var last: suspend (HostMediaPayload) -> Boolean = onShare

    fun share() = run(onShare)
    fun save() = run(onSave)
    fun retry() = run(last)
    fun writeFailed() { status = AttachmentTransferStatus.FAILED }

    private fun run(deliver: suspend (HostMediaPayload) -> Boolean) {
        if (status == AttachmentTransferStatus.LOADING) return
        last = deliver
        status = AttachmentTransferStatus.LOADING
        scope.launch {
            var next: AttachmentTransferStatus? = AttachmentTransferStatus.FAILED
            try {
                next = when (val result = load()) {
                    is HostCallResult.Failure ->
                        if (result.error.isNotFound) AttachmentTransferStatus.GONE else AttachmentTransferStatus.FAILED
                    is HostCallResult.Success -> if (deliver(result.value)) null else AttachmentTransferStatus.FAILED
                }
            } finally {
                status = next
            }
        }
    }
}

@Composable
internal fun rememberAttachmentTransfer(attachment: MessageAttachmentRef, content: RichContentScope?): AttachmentTransfer {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val io = LocalAttachmentDispatchers.current.io
    val key = attachment.attachmentId
    var saving by remember(key) { mutableStateOf<HostMediaPayload?>(null) }
    var transfer by remember(key) { mutableStateOf<AttachmentTransfer?>(null) }
    val saver = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) { uri ->
        val payload = saving
        saving = null
        if (uri != null && payload != null) scope.launch {
            if (!withContext(io) { writeDocument(context, uri, payload.bytes) }) transfer?.writeFailed()
        }
    }
    return transfer ?: remember(key, content) {
        fun named(payload: HostMediaPayload) = attachment.name.ifBlank { payload.name }
        AttachmentTransfer(
            scope = scope,
            load = {
                content?.let { withContext(io) { it.loadAttachment(context, attachment) } }
                    ?: HostCallResult.Failure(si.goat.mobile.core.media.HostCallError.notAttached)
            },
            onShare = { payload ->
                RichContentSharing.shareBytesInBackground(
                    context, named(payload), attachment.mimeType.ifBlank { payload.mimeType }, payload.bytes, io,
                )
            },
            onSave = { payload ->
                saving = payload
                runCatching { saver.launch(named(payload)) }.isSuccess
            },
        )
    }.also { transfer = it }
}

/** Save to a place the person picks, or share with another app. After a failure it tries the same again. */
@Composable
internal fun AttachmentTransferButton(name: String, transfer: AttachmentTransfer) {
    val colors = GoatTheme.colors
    var open by remember { mutableStateOf(false) }
    val failed = transfer.status == AttachmentTransferStatus.FAILED
    Box {
        IconButton(
            onClick = { if (failed) transfer.retry() else open = true },
            enabled = transfer.status != AttachmentTransferStatus.LOADING,
            modifier = Modifier.size(GoatTokens.MinTouchTarget).testTag(ATTACHMENT_TRANSFER_TAG),
        ) {
            Icon(
                imageVector = if (failed) Icons.Rounded.Refresh else Icons.Rounded.SaveAlt,
                contentDescription = stringResource(if (failed) R.string.b34_file_retry_named else R.string.b34_file_save_named, name),
                tint = colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            DropdownMenuItem(
                text = { Text(stringResource(R.string.b34_file_save)) },
                leadingIcon = { Icon(Icons.Rounded.SaveAlt, contentDescription = null) },
                onClick = {
                    open = false
                    transfer.save()
                },
            )
            DropdownMenuItem(
                text = { Text(stringResource(R.string.action_share)) },
                leadingIcon = { Icon(Icons.Rounded.Share, contentDescription = null) },
                onClick = {
                    open = false
                    transfer.share()
                },
            )
        }
    }
}
