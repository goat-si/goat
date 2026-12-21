package si.goat.mobile.features.threads.newtask

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuButton
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.adaptive.adaptiveComposerInput
import si.goat.mobile.designsystem.components.GoatComposerCapsule
import si.goat.mobile.designsystem.components.GoatComposerFieldText
import si.goat.mobile.designsystem.components.GoatComposerSendButton
import si.goat.mobile.features.threads.detail.ComposerCompactModelTrigger
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Floating draft composer capsule matching RN Thread--new-thread-draft (+, Ask anything, model trigger, ↑). */
@Composable
internal fun NewTaskDraftComposerBar(
    requestId: String,
    environmentId: String,
    coreClient: GoatCoreClient,
    text: String,
    attachments: List<ComposerAttachment>,
    submitting: Boolean,
    connected: Boolean,
    canSend: Boolean,
    sendBlockedReason: String?,
    selection: ComposerSelection,
    model: ComposerModelOption?,
    hasModels: Boolean,
    onTextChange: (String) -> Unit,
    onAttachmentsAdded: (List<ComposerAttachment>) -> Int,
    onRemoveAttachment: (String) -> Unit,
    onOpenModelPicker: () -> Unit,
    onSend: () -> Unit,
    isFleetTarget: Boolean = false,
    uploadEnvironmentId: String = environmentId,
) {
    val expanded = attachments.isNotEmpty() || text.contains('\n')
    // Drafts have no saved thread persistence toggle; keep file capability queries real while hiding Persistence mode.
    val draftAttachHostCalls = remember(coreClient) {
        object : ComposerAttachHostCalls by coreClient {
            override suspend fun getThreadPersistenceState(threadId: String): CoreValueResult<ThreadPersistenceState> =
                CoreValueResult.Success(ThreadPersistenceState(supported = false, enabled = false, disabled = true))
        }
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = GoatLayout.ComposerScreenInset)
            .padding(top = 4.dp, bottom = 10.dp),
    ) {
        GoatComposerCapsule(
            modifier = Modifier.fillMaxWidth(),
            expanded = expanded,
            leading = {
                ComposerAttachmentMenuButton(
                    threadId = "draft:$requestId",
                    environmentId = uploadEnvironmentId,
                    coreClient = coreClient,
                    existingAttachmentCount = attachments.size,
                    onAttachmentsAdded = onAttachmentsAdded,
                    disabled = submitting,
                    isDraft = true,
                    hostCalls = draftAttachHostCalls,
                )
            },
            accessory = if (attachments.isEmpty()) {
                null
            } else {
                {
                    Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)) {
                        ComposerAttachmentStrip(
                            attachments = attachments,
                            onRemove = { id -> if (!submitting) onRemoveAttachment(id) },
                        )
                    }
                }
            },
            field = {
                GoatComposerFieldText(
                    value = text,
                    onValueChange = onTextChange,
                    placeholder = "Ask anything",
                    enabled = !submitting,
                    modifier = Modifier.adaptiveComposerInput(),
                )
            },
            rail = if (!hasModels) {
                null
            } else {
                {
                    ComposerCompactModelTrigger(
                        selection = selection,
                        model = model,
                        enabled = !submitting,
                        onClick = onOpenModelPicker,
                    )
                }
            },
            action = {
                val deferred = isNewTaskDeliveryDeferred(isFleetTarget = isFleetTarget, connected = connected)
                GoatComposerSendButton(
                    canSend = canSend,
                    isRunning = false,
                    onSend = onSend,
                    onStop = {},
                    sendContentDescription = sendBlockedReason ?: if (deferred) "Queue message" else "Send message",
                )
            },
        )
    }
}

/** RN NewTaskWorkspaceIcon (NewTaskWorkspaceIcon.tsx): folder for Local, folder + mini branch badge for worktree. */
@Composable
internal fun NewTaskWorkspaceIcon(mode: NewTaskWorkspaceMode, worktreePath: String?, tint: Color) {
    if (mode == NewTaskWorkspaceMode.LOCAL && worktreePath == null) {
        Icon(Icons.Outlined.Folder, contentDescription = null, tint = tint, modifier = Modifier.size(16.dp))
    } else {
        Box(Modifier.size(18.dp)) {
            Icon(
                imageVector = Icons.Outlined.Folder,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(15.dp).align(Alignment.TopStart),
            )
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.CallSplit,
                contentDescription = null,
                tint = tint,
                modifier = Modifier
                    .size(10.dp)
                    .align(Alignment.BottomEnd)
                    .offset(x = 2.dp, y = 1.dp),
            )
        }
    }
}
