package si.goat.mobile.features.newtask

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.rounded.AllInclusive
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.ComposerAttachHostCalls
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskWorkspaceMode
import si.goat.mobile.core.ThreadPersistenceState
import si.goat.mobile.features.composerattach.ComposerAttachmentMenuButton
import si.goat.mobile.ui.adaptive.adaptiveComposerInput
import si.goat.mobile.ui.components.GoatComposerCapsule
import si.goat.mobile.ui.components.GoatComposerFieldText
import si.goat.mobile.ui.components.GoatComposerSendButton
import si.goat.mobile.ui.components.GoatGlyphRenderingMode
import si.goat.mobile.ui.components.GoatProviderGlyph
import si.goat.mobile.ui.features.thread.composerChipAccessibilityLabel
import si.goat.mobile.ui.features.thread.composerChipIndicators
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
                    environmentId = environmentId,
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
                    DraftAttachmentChipRow(
                        attachments = attachments,
                        enabled = !submitting,
                        onRemove = onRemoveAttachment,
                    )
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
                    DraftComposerModelTrigger(
                        selection = selection,
                        model = model,
                        enabled = !submitting,
                        onClick = onOpenModelPicker,
                    )
                }
            },
            action = {
                GoatComposerSendButton(
                    canSend = canSend,
                    isRunning = false,
                    onSend = onSend,
                    onStop = {},
                    sendContentDescription = sendBlockedReason ?: if (!connected) "Queue message" else "Send message",
                )
            },
        )
    }
}

/** Compact monochrome `[bolt?] [provider glyph] [infinity?] ⌄` model trigger inside the draft capsule. */
@Composable
private fun DraftComposerModelTrigger(
    selection: ComposerSelection,
    model: ComposerModelOption?,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    val indicators = composerChipIndicators(selection, model)
    val description = composerChipAccessibilityLabel(selection, indicators)
    val tint = if (enabled) colors.foreground else colors.foregroundTertiary
    Row(
        modifier = Modifier
            .height(GoatLayout.MinTouchTarget)
            .clip(RoundedCornerShape(12.dp))
            .semantics(mergeDescendants = true) { contentDescription = description }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        repeat(indicators.speedBolts) {
            Icon(
                imageVector = Icons.Rounded.Bolt,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(13.dp),
            )
        }
        GoatProviderGlyph(
            provider = model?.provider,
            modelId = selection.modelId,
            size = 18.dp,
            renderingMode = GoatGlyphRenderingMode.MONOCHROME,
            tint = tint,
        )
        if (indicators.persistent) {
            Icon(
                imageVector = Icons.Rounded.AllInclusive,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(14.dp),
            )
        }
        Icon(
            imageVector = Icons.Rounded.KeyboardArrowDown,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(16.dp),
        )
    }
}

@Composable
private fun DraftAttachmentChipRow(
    attachments: List<ComposerAttachment>,
    enabled: Boolean,
    onRemove: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 12.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        attachments.forEach { attachment ->
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            ) {
                Row(
                    modifier = Modifier.padding(start = 10.dp, end = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = "${attachment.name} (${attachment.sizeLabel})",
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    IconButton(
                        onClick = { onRemove(attachment.id) },
                        enabled = enabled,
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Close,
                            contentDescription = "Remove attachment",
                            tint = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
        }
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
