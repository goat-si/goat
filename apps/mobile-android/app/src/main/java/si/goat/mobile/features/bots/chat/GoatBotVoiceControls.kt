package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.GraphicEq
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceInputBar
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.live.LiveVoiceCallEntry
import si.goat.mobile.features.voice.live.buildLiveV2TargetRef
import si.goat.mobile.features.voice.live.rememberLiveVoiceCallEntry

/**
 * Remembered [VoiceDraftBinding] connecting the GOAT Bot composer's draft text to
 * [VoiceInputBar] and [LocalGlobalVoiceInputRegistry] (RN `useGoatBotDictation.ts`).
 */
internal class GoatBotVoiceDraftBinding(
    private val ownerKey: String,
) : VoiceDraftBinding {
    private var currentText: String = ""
    private var currentOnChange: (String) -> Unit = {}
    private var revision: Long = 0L

    fun sync(text: String, onChange: (String) -> Unit) {
        if (text != currentText) {
            currentText = text
            revision += 1L
        }
        currentOnChange = onChange
    }

    override fun capture(): VoiceDraftSnapshot {
        val caret = currentText.length
        return VoiceDraftSnapshot(
            ownerKey = ownerKey,
            text = currentText,
            selectionStart = caret,
            selectionEnd = caret,
            revision = revision,
        )
    }

    override fun commit(text: String, caret: Int) {
        currentText = text
        revision += 1L
        currentOnChange(text)
    }
}

internal fun goatBotDictationOwnerKey(environmentId: String?, threadId: String?): String =
    "bot:${environmentId.orEmpty()}:${threadId.orEmpty()}"

/**
 * Embedded dictation control for [GoatBotComposerBar] matching RN `GoatBotComposer.tsx:397-410`
 * and `Wave11FDictationControl`.
 */
@Composable
internal fun GoatBotDictationControl(
    environmentId: String?,
    threadId: String?,
    botName: String,
    transcriber: VoiceTranscriber,
    draftText: String,
    disabled: Boolean,
    isFocused: Boolean,
    onDraftChange: (String) -> Unit,
    onSend: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val ownerKey = goatBotDictationOwnerKey(environmentId, threadId)
    val binding = remember(ownerKey) { GoatBotVoiceDraftBinding(ownerKey) }
    binding.sync(draftText, onDraftChange)
    VoiceInputBar(
        ownerKey = ownerKey,
        draft = binding,
        onSend = onSend,
        showIdleSend = false,
        transcriber = transcriber,
        label = botName,
        disabled = disabled,
        isFocused = isFocused,
        unregisterDraftOnDispose = true,
        registry = LocalGlobalVoiceInputRegistry.current,
        embedded = true,
        modifier = modifier,
    )
}

@Composable
internal fun isGoatBotDictationActive(environmentId: String?, threadId: String?): Boolean {
    val snapshot by LocalGlobalVoiceInputRegistry.current.snapshot.collectAsStateWithLifecycle()
    return snapshot.ownerKey == goatBotDictationOwnerKey(environmentId, threadId) &&
        snapshot.state.phase != VoicePhase.IDLE
}

/**
 * Empty-draft LiveVoiceV2 primary trigger button matching RN `LivePrimaryAction` in
 * `GoatBotComposer.tsx:419-435` with Recessed Precision tactile monochrome geometry.
 */
@Composable
internal fun GoatBotLiveVoiceTriggerButton(
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val fill = if (enabled) colors.primary else colors.foregroundMuted
    Box(
        modifier = modifier
            .sizeIn(
                minWidth = GoatLayout.MinTouchTarget,
                minHeight = GoatLayout.MinTouchTarget,
            )
            .clip(CircleShape)
            .alpha(if (enabled) 1f else 0.5f)
            .semantics { contentDescription = "Start live voice" }
            .clickable(
                enabled = enabled,
                role = Role.Button,
                onClickLabel = "Start live voice",
                onClick = onClick,
            ),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(GoatLayout.ComposerActionCircle)
                .clip(CircleShape)
                .background(fill),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Rounded.GraphicEq,
                contentDescription = null,
                tint = colors.onPrimary,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

/**
 * Bot chat's entry to the app's live call, bound to `(environmentId, threadId, botId)` (`S1-04`, `P0-C9`). Null without
 * a machine or a conversation.
 */
@Composable
internal fun rememberGoatBotLiveVoiceEntry(
    coreClient: GoatCoreClient,
    environmentId: String?,
    threadId: String?,
    botId: String?,
    title: String,
): LiveVoiceCallEntry? {
    val env = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    val tid = threadId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    val cleanBot = botId?.trim()?.takeIf { it.isNotEmpty() }
    val targetRef = buildLiveV2TargetRef(tid, cleanBot) ?: if (cleanBot != null) "bot:$cleanBot:$tid" else "thread:$tid"
    return rememberLiveVoiceCallEntry(coreClient, env, targetRef, title)
}
