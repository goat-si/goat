package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.semantics
import si.goat.mobile.R

/** Test tag of the trailing chevron a file row shows only when a tap opens the file (audit N9-105). */
internal const val ATTACHMENT_OPEN_CHEVRON_TAG = "attachment-open-chevron"

/**
 * Tap and long-press of a message file row. RN's row always opens its file (`MessageAttachments.tsx:117-138`,
 * the ThreadAttachment route there needs no thread). Here the row opens only when [canOpen], so a row that
 * cannot open offers only the long-press share and no tap at all: no button role and no tap action for
 * TalkBack, and the caller hides its chevron and "Open" label (audit N9-105).
 *
 * @param canOpen a tap would open the file (a PDF preview, or a registered ThreadAttachment with a thread).
 * @param tapEnabled false while the row is busy, so a second tap waits.
 * @param canLongPress the long-press share has a host to read the file from.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun Modifier.attachmentRowInteraction(
    canOpen: Boolean,
    tapEnabled: Boolean,
    canLongPress: Boolean,
    onOpen: () -> Unit,
    onLongPress: () -> Unit,
): Modifier {
    val currentLongPress by rememberUpdatedState(onLongPress)
    val shareLabel = stringResource(R.string.action_share)
    return when {
        canOpen -> combinedClickable(
            enabled = tapEnabled || canLongPress,
            role = Role.Button,
            onClick = { if (tapEnabled) onOpen() },
            onLongClick = if (canLongPress) ({ currentLongPress() }) else null,
            onLongClickLabel = if (canLongPress) shareLabel else null,
        )
        canLongPress -> pointerInput(Unit) { detectTapGestures(onLongPress = { currentLongPress() }) }
            .semantics {
                onLongClick(label = shareLabel) {
                    currentLongPress()
                    true
                }
            }
        else -> this
    }
}
