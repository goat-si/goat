package si.goat.mobile.features.richcontent.media

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTokens

private fun mediaActionIcon(id: MediaActionId): ImageVector = when (id) {
    MediaActionId.COPY_FULL_PATH,
    MediaActionId.COPY_RELATIVE_PATH,
    -> Icons.Outlined.ContentCopy
    MediaActionId.COPY_URL -> Icons.Outlined.Link
    MediaActionId.OPEN_FILE -> Icons.AutoMirrored.Outlined.OpenInNew
    MediaActionId.COPY_IMAGE -> Icons.Outlined.Image
    MediaActionId.SAVE -> Icons.Outlined.Share
}

/**
 * Port of RN `components/MediaActionsMenu.tsx` for both the gallery header trigger button and the
 * long-press menu on [RichMarkdownImage], using [GoatMenu] for opaque bordered popover chrome and
 * monochrome leading icons (`ThreadFile--file-actions-menu.png`).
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
    val menuItems = actions.map { action ->
        GoatMenuAction(
            id = action.id.name,
            title = action.title,
            icon = mediaActionIcon(action.id),
            enabled = action.enabled,
            onClick = { onSelect(action.id) },
        )
    }
    GoatMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        items = menuItems,
        title = title?.takeIf { it.isNotBlank() },
    )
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
        Box(
            modifier = Modifier
                .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                .clip(CircleShape)
                .semantics { contentDescription = mediaActionsA11y }
                .clickable(role = Role.Button, onClick = { expanded = true }),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                modifier = Modifier
                    .size(GoatLayout.HeaderActionButtonSize)
                    .clip(CircleShape)
                    .background(GoatTokens.DarkCard.copy(alpha = 0.72f), CircleShape)
                    .border(GoatLayout.BorderWidth, GoatTokens.DarkBorder.copy(alpha = 0.85f), CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    imageVector = Icons.Outlined.MoreHoriz,
                    contentDescription = null,
                    tint = iconTint,
                    modifier = Modifier.size(GoatLayout.HeaderIconSize),
                )
            }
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
