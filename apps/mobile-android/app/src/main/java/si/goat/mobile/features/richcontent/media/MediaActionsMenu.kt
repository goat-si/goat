package si.goat.mobile.features.richcontent.media

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Port of RN `components/MediaActionsMenu.tsx` for both the gallery header trigger button and the
 * long-press menu on [RichMarkdownImage].
 */
@Composable
internal fun MediaActionsDropdown(
    expanded: Boolean,
    title: String?,
    actions: List<MediaActionSpec>,
    onDismiss: () -> Unit,
    onSelect: (MediaActionId) -> Unit,
) {
    if (actions.isEmpty()) return
    val colors = GoatTheme.colors
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        modifier = Modifier.widthIn(min = 200.dp, max = 300.dp),
    ) {
        if (!title.isNullOrBlank()) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            )
            HorizontalDivider(color = colors.divider)
        }
        actions.forEach { action ->
            DropdownMenuItem(
                text = {
                    Text(
                        text = action.title,
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (action.enabled) colors.foreground else colors.foregroundMuted,
                    )
                },
                enabled = action.enabled,
                onClick = {
                    onDismiss()
                    onSelect(action.id)
                },
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            )
        }
    }
}

/**
 * Ellipsis header trigger button matching RN `MediaActionsMenu` when rendered without children
 * (`MediaActionsMenu.tsx:35-48`, `MediaImagePreview.tsx:48`). Hidden when [actions] is empty.
 */
@Composable
internal fun MediaActionsMenuButton(
    title: String?,
    actions: List<MediaActionSpec>,
    onSelect: (MediaActionId) -> Unit,
    iconTint: Color = GoatTokens.DarkPrimaryInk,
    modifier: Modifier = Modifier,
) {
    if (actions.isEmpty()) return
    var expanded by remember { mutableStateOf(false) }
    val mediaActionsA11y = stringResource(R.string.media_actions_a11y)

    Box(modifier = modifier) {
        IconButton(
            onClick = { expanded = true },
            modifier = Modifier
                .size(GoatTokens.MinTouchTarget)
                .semantics { contentDescription = mediaActionsA11y },
        ) {
            Icon(
                imageVector = Icons.Outlined.MoreHoriz,
                contentDescription = null,
                tint = iconTint,
                modifier = Modifier.size(22.dp),
            )
        }
        MediaActionsDropdown(
            expanded = expanded,
            title = title,
            actions = actions,
            onDismiss = { expanded = false },
            onSelect = onSelect,
        )
    }
}

/** Alert dialog surfaced when an async media action fails (RN `Dialog.alert`, `state/mediaActions.ts`). */
@Composable
internal fun MediaActionErrorDialog(
    error: MediaActionError,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(error.title) },
        text = { Text(error.message) },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(R.string.action_ok))
            }
        },
    )
}

/**
 * Executes one [MediaActionId] against [context], [reference], and [resolveMedia], returning a
 * [MediaActionError] on failure or `null` on success.
 */
internal suspend fun executeMediaAction(
    actionId: MediaActionId,
    context: Context,
    reference: MediaReference?,
    resolveMedia: suspend () -> DecodedMedia,
    io: CoroutineDispatcher = Dispatchers.IO,
): MediaActionError? = when (actionId) {
    MediaActionId.COPY_FULL_PATH -> {
        val fileRef = reference as? MediaReference.File ?: return null
        val copied = RichContentSharing.copyText(
            context = context,
            text = formatFilePathForClipboard(fileRef.path),
            label = context.getString(R.string.media_clip_file_path),
        )
        if (copied) null else MediaActionError(
            context.getString(R.string.media_copy_path_failed_title),
            context.getString(R.string.common_try_again_period),
        )
    }

    MediaActionId.COPY_RELATIVE_PATH -> {
        val fileRef = reference as? MediaReference.File ?: return null
        val relative = fileRef.relativePath?.takeIf { it.isNotBlank() } ?: return null
        val copied = RichContentSharing.copyText(
            context = context,
            text = formatFilePathForClipboard(relative, fileRef.path),
            label = context.getString(R.string.media_clip_relative_path),
        )
        if (copied) null else MediaActionError(
            context.getString(R.string.media_copy_path_failed_title),
            context.getString(R.string.common_try_again_period),
        )
    }

    MediaActionId.COPY_URL -> {
        val urlRef = reference as? MediaReference.Url ?: return null
        val copied = RichContentSharing.copyText(
            context = context,
            text = urlRef.url,
            label = context.getString(R.string.media_clip_url),
        )
        if (copied) null else MediaActionError(
            context.getString(R.string.media_copy_url_failed_title),
            context.getString(R.string.common_try_again_period),
        )
    }

    MediaActionId.OPEN_FILE -> {
        val openTitle = context.getString(R.string.media_open_file_failed_title)
        when (val media = resolveMedia()) {
            is DecodedMedia.Raster -> {
                val opened = MediaFileActions.openInFileViewer(
                    context = context,
                    fileName = media.name,
                    mimeType = media.mimeType,
                    bytes = media.bytes,
                    io = io,
                )
                if (opened) null else MediaActionError(
                    openTitle,
                    context.getString(R.string.media_open_file_no_app),
                )
            }
            is DecodedMedia.Svg -> {
                val opened = MediaFileActions.openInFileViewer(
                    context = context,
                    fileName = media.name,
                    mimeType = media.mimeType,
                    bytes = media.bytes,
                    io = io,
                )
                if (opened) null else MediaActionError(
                    openTitle,
                    context.getString(R.string.media_open_file_no_app),
                )
            }
            is DecodedMedia.Failed -> MediaActionError(
                title = openTitle,
                message = media.message ?: context.getString(R.string.media_file_load_failed),
            )
        }
    }

    MediaActionId.COPY_IMAGE -> {
        val copyImageTitle = context.getString(R.string.media_copy_image_failed_title)
        val tryAgain = context.getString(R.string.common_try_again_period)
        when (val media = resolveMedia()) {
            is DecodedMedia.Raster -> {
                val copied = MediaFileActions.copyImageToClipboard(
                    context = context,
                    fileName = media.name,
                    mimeType = media.mimeType,
                    bytes = media.bytes,
                    io = io,
                )
                if (copied) null else MediaActionError(copyImageTitle, tryAgain)
            }
            is DecodedMedia.Svg -> MediaActionError(copyImageTitle, tryAgain)
            is DecodedMedia.Failed -> MediaActionError(
                title = copyImageTitle,
                message = media.message ?: context.getString(R.string.media_image_load_failed),
            )
        }
    }

    MediaActionId.SAVE -> {
        val shareTitle = context.getString(R.string.media_share_file_failed_title)
        val tryAgain = context.getString(R.string.common_try_again_period)
        when (val media = resolveMedia()) {
            is DecodedMedia.Raster -> {
                val shared = MediaFileActions.shareMediaBytes(
                    context = context,
                    fileName = media.name,
                    mimeType = media.mimeType,
                    bytes = media.bytes,
                    io = io,
                )
                if (shared) null else MediaActionError(shareTitle, tryAgain)
            }
            is DecodedMedia.Svg -> {
                val shared = MediaFileActions.shareMediaBytes(
                    context = context,
                    fileName = media.name,
                    mimeType = media.mimeType,
                    bytes = media.bytes,
                    io = io,
                )
                if (shared) null else MediaActionError(shareTitle, tryAgain)
            }
            is DecodedMedia.Failed -> MediaActionError(
                title = shareTitle,
                message = media.message ?: context.getString(R.string.media_file_load_failed),
            )
        }
    }
}
