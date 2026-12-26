package si.goat.mobile.features.threads.attach

import android.content.Context
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.detail.CameraCaptureUriStore

/**
 * Inline agent question attachment picker, attachment strip, and custom-answer wrapper mirroring
 * RN `apps/mobile/src/features/threads/QuestionAttachments.tsx:39-248`.
 *
 * - Hidden completely when [allowCustomAnswer] is `false`.
 * - `+` attachment button is gated on environment capability `questionAttachments`
 *   ([ComposerAttachHostCalls.getQuestionAttachmentsCapability]).
 * - Shares `PROVIDER_SEND_TURN_MAX_ATTACHMENTS` (100) across every question of the ask request via
 *   [otherQuestionsAttachmentCount] and reuses the composer's native pickers, validation, and strip.
 */
@Composable
fun QuestionAttachments(
    askId: String,
    questionId: String,
    allowCustomAnswer: Boolean,
    environmentId: String,
    attachments: List<ComposerAttachment>,
    otherQuestionsAttachmentCount: Int,
    disabled: Boolean,
    hostCalls: ComposerAttachHostCalls,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int,
    onRemoveAttachment: (String) -> Unit,
    modifier: Modifier = Modifier,
    decodeDispatcher: CoroutineDispatcher = Dispatchers.IO,
    createCameraOutputUri: (Context) -> Uri? = CameraCaptureUriStore::createPendingCaptureUri,
    customAnswerContent: @Composable RowScope.() -> Unit = {},
) {
    if (!allowCustomAnswer) return

    var menuExpanded by remember(askId, questionId) { mutableStateOf(false) }
    var questionCapability by remember(hostCalls, environmentId) { mutableStateOf(false) }
    var fileCapability by remember(hostCalls, environmentId) {
        mutableStateOf<ComposerFileAttachmentCapability?>(null)
    }

    LaunchedEffect(disabled) {
        if (disabled) menuExpanded = false
    }

    LaunchedEffect(hostCalls, environmentId) {
        if (environmentId.isBlank()) {
            questionCapability = false
            fileCapability = null
            return@LaunchedEffect
        }
        questionCapability = when (val cap = hostCalls.getQuestionAttachmentsCapability(environmentId)) {
            is CoreValueResult.Success -> cap.value
            is CoreValueResult.Failure -> false
        }
        fileCapability = when (val cap = hostCalls.getComposerFileAttachmentCapability(environmentId)) {
            is CoreValueResult.Success -> cap.value
            is CoreValueResult.Failure -> null
        }
    }

    val canAttach = canShowQuestionAttachments(
        allowCustomAnswer = allowCustomAnswer,
        capabilitySupported = questionCapability,
    )
    val supportsFiles = fileCapability?.supported == true
    val maxUploadBytes: Long? = fileCapability
        ?.takeIf { it.supported }
        ?.maxUploadBytes

    val menuItems = remember(supportsFiles) {
        buildQuestionAttachmentMenuItems(supportsFiles = supportsFiles)
    }

    val picker = rememberAttachmentPickerController(
        existingCount = attachments.size,
        totalSharedCount = attachments.size + otherQuestionsAttachmentCount.coerceAtLeast(0),
        supportsFiles = supportsFiles,
        maxVideoBytes = maxUploadBytes,
        maxFileBytes = maxUploadBytes,
        failureMode = AttachmentPickerFailureMode.QUESTION,
        onAttachmentsAdded = onAttachmentsAdded,
        createCameraOutputUri = createCameraOutputUri,
    )

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (attachments.isNotEmpty()) {
            ComposerAttachmentStrip(
                attachments = attachments,
                onRemove = { attachmentId ->
                    if (!disabled) onRemoveAttachment(attachmentId)
                },
                decodeDispatcher = decodeDispatcher,
                onOpen = rememberComposerAttachmentViewer(attachments),
                canRemove = !disabled,
            )
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (canAttach) {
                Box {
                    ComposerPlusButton(
                        enabled = !disabled,
                        onClick = { menuExpanded = true },
                    )
                    ComposerAttachmentDropdownMenu(
                        expanded = menuExpanded,
                        items = menuItems,
                        onDismissRequest = { menuExpanded = false },
                        onSelectAction = { actionId ->
                            menuExpanded = false
                            when (actionId) {
                                ComposerAttachmentMenuActionId.PHOTOS -> picker.pickPhotos()
                                ComposerAttachmentMenuActionId.CAMERA -> picker.takePhoto()
                                ComposerAttachmentMenuActionId.FILES -> picker.pickFiles()
                                ComposerAttachmentMenuActionId.MEDIA_STUDIO,
                                ComposerAttachmentMenuActionId.PERSISTENCE,
                                -> Unit
                            }
                        },
                    )
                }
            }
            customAnswerContent()
        }
    }
}
