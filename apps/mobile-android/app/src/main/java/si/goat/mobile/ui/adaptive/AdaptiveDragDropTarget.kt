package si.goat.mobile.ui.adaptive

import android.app.Activity
import android.content.ClipData
import android.content.ContentResolver
import android.content.Context
import android.content.ContextWrapper
import android.net.Uri
import android.provider.OpenableColumns
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.border
import androidx.compose.foundation.draganddrop.dragAndDropTarget
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.draganddrop.DragAndDropEvent
import androidx.compose.ui.draganddrop.DragAndDropTarget
import androidx.compose.ui.draganddrop.mimeTypes
import androidx.compose.ui.draganddrop.toAndroidDragEvent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.app.ActivityCompat
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Extracts raw [AdaptiveDropCandidate] items from an Android [ClipData], querying [ContentResolver]
 * for display name, byte size, and MIME type on every `content://` URI item.
 */
internal fun extractDropCandidatesFromClipData(
    clipData: ClipData?,
    contentResolver: ContentResolver?,
): List<AdaptiveDropCandidate> {
    if (clipData == null || clipData.itemCount <= 0) return emptyList()
    val description = clipData.description
    val singleDescriptionMime = if (description != null && description.mimeTypeCount == 1) {
        description.getMimeType(0)
    } else {
        null
    }

    val candidates = ArrayList<AdaptiveDropCandidate>(clipData.itemCount)
    for (index in 0 until clipData.itemCount) {
        val item = clipData.getItemAt(index) ?: continue
        val uri = item.uri
        if (uri != null) {
            val meta = queryUriMetadata(uri, contentResolver)
            candidates += AdaptiveDropCandidate.UriItem(
                uriString = uri.toString(),
                displayName = meta.displayName,
                mimeType = meta.mimeType ?: singleDescriptionMime,
                sizeBytes = meta.sizeBytes,
            )
            continue
        }
        val plainText = item.text?.toString()
        if (plainText != null) {
            candidates += AdaptiveDropCandidate.TextItem(
                text = plainText,
                mimeType = "text/plain",
            )
            continue
        }
        val htmlText = item.htmlText
        if (htmlText != null) {
            candidates += AdaptiveDropCandidate.TextItem(
                text = htmlText,
                mimeType = "text/html",
            )
        }
    }
    return candidates
}

private data class DroppedUriMeta(
    val displayName: String?,
    val sizeBytes: Long?,
    val mimeType: String?,
)

private fun queryUriMetadata(
    uri: Uri,
    resolver: ContentResolver?,
): DroppedUriMeta {
    if (resolver == null) return DroppedUriMeta(null, null, null)
    val mimeType = runCatching { resolver.getType(uri) }.getOrNull()?.trim()?.takeIf { it.isNotEmpty() }
    var displayName: String? = null
    var sizeBytes: Long? = null
    runCatching {
        resolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
            null,
            null,
            null,
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (nameIndex >= 0 && !cursor.isNull(nameIndex)) {
                    displayName = cursor.getString(nameIndex)?.trim()?.takeIf { it.isNotEmpty() }
                }
                val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
                    sizeBytes = cursor.getLong(sizeIndex)
                }
            }
        }
    }
    return DroppedUriMeta(displayName = displayName, sizeBytes = sizeBytes, mimeType = mimeType)
}

/**
 * Attaches a split-pane drag-and-drop target onto the adaptive detail column (PAR-15).
 * Validates every dropped URI/text item through [AdaptiveDragDropGuard] and publishes the result
 * to [handoff] so the active composer can ingest safe attachments or snippets.
 */
@OptIn(ExperimentalFoundationApi::class)
fun Modifier.adaptiveSplitPaneDropTarget(
    handoff: AdaptiveDragDropHandoffChannel,
    enabled: Boolean = true,
    limits: AdaptiveDragDropLimits = AdaptiveDragDropLimits(),
    onDropEvaluated: ((AdaptiveDropResult) -> Unit)? = null,
): Modifier = composed {
    if (!enabled) return@composed Modifier
    val context = LocalContext.current
    val activity = remember(context) { context.findActivityOrNull() }
    val colors = GoatTheme.colors
    val target = remember(handoff, context, activity, limits, onDropEvaluated) {
        object : DragAndDropTarget {
            override fun onEntered(event: DragAndDropEvent) {
                handoff.onDragHoverChanged(true)
            }

            override fun onExited(event: DragAndDropEvent) {
                handoff.onDragHoverChanged(false)
            }

            override fun onEnded(event: DragAndDropEvent) {
                handoff.onDragHoverChanged(false)
            }

            override fun onDrop(event: DragAndDropEvent): Boolean {
                handoff.onDragHoverChanged(false)
                val androidEvent = event.toAndroidDragEvent()
                val clipData = androidEvent.clipData
                val hasContentUri = clipData != null && (0 until clipData.itemCount).any { idx ->
                    val uriStr = clipData.getItemAt(idx)?.uri?.toString().orEmpty()
                    AdaptiveDragDropGuard.isAllowedContentUri(uriStr)
                }
                if (activity != null && hasContentUri) {
                    runCatching { ActivityCompat.requestDragAndDropPermissions(activity, androidEvent) }
                }
                val candidates = extractDropCandidatesFromClipData(
                    clipData = clipData,
                    contentResolver = context.contentResolver,
                )
                val result = AdaptiveDragDropGuard.validateCandidates(
                    candidates = candidates,
                    limits = limits,
                )
                onDropEvaluated?.invoke(result)
                return handoff.submitDrop(result)
            }
        }
    }

    val hoverModifier = if (handoff.isDragHovering) {
        Modifier.border(width = 1.5.dp, color = colors.focus)
    } else {
        Modifier
    }

    Modifier
        .dragAndDropTarget(
            shouldStartDragAndDrop = { event ->
                AdaptiveDragDropGuard.canAcceptMimeDescriptions(event.mimeTypes())
            },
            target = target,
        )
        .then(hoverModifier)
}

private tailrec fun Context.findActivityOrNull(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivityOrNull()
    else -> null
}
