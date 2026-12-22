package si.goat.mobile.features.settings.scheduledtasks

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceInputBar
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceTranscriber

/** The task prompt as the dictation's draft. A transcript lands in the prompt it was started for, or nowhere. */
internal class ScheduledTaskVoiceDraft(private val ownerKey: String) : VoiceDraftBinding {
    private var current = ""
    private var revision = 0L
    private var onChange: (String) -> Unit = {}

    fun sync(text: String, onChange: (String) -> Unit) {
        if (text != current) {
            current = text
            revision += 1L
        }
        this.onChange = onChange
    }

    override fun capture() = VoiceDraftSnapshot(ownerKey, current, current.length, current.length, revision)

    override fun commit(text: String, caret: Int) {
        current = text
        revision += 1L
        onChange(text)
    }
}

internal fun scheduledTaskDictationKey(environmentId: String?, taskId: String?): String =
    "scheduled-task:${environmentId.orEmpty()}:${taskId ?: "new"}"

/** True while a dictation still writes into this prompt, so Save waits for it (SettingsScheduledTasksRouteScreen.tsx:507). */
@Composable
internal fun isScheduledTaskDictating(ownerKey: String): Boolean {
    val snapshot by LocalGlobalVoiceInputRegistry.current.snapshot.collectAsStateWithLifecycle()
    return snapshot.ownerKey == ownerKey && snapshot.state.phase != VoicePhase.IDLE && snapshot.state.phase != VoicePhase.ERROR
}

@Composable
internal fun ScheduledTaskDictation(
    ownerKey: String,
    transcriber: VoiceTranscriber,
    prompt: String,
    label: String,
    enabled: Boolean,
    onPromptChange: (String) -> Unit,
) {
    val draft = remember(ownerKey) { ScheduledTaskVoiceDraft(ownerKey) }
    draft.sync(prompt, onPromptChange)
    VoiceInputBar(
        ownerKey = ownerKey,
        draft = draft,
        onSend = null,
        transcriber = transcriber,
        label = label,
        disabled = !enabled,
        unregisterDraftOnDispose = true,
        embedded = true,
    )
}
