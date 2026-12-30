package si.goat.mobile.features.settings.pages

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsBeta16Controller
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Full Microphone settings screen combining existing environment voice-model management with
 * `S5-01` Live Voice (BYOK) (`PR #6862` parity; RN `LiveVoiceSettingsSection.tsx`).
 */
@Composable
internal fun SettingsMicrophoneScreen(
    page: SettingsPage,
    snapshot: SettingsSuiteSnapshot,
    viewModel: SettingsSuiteViewModel,
    actions: SettingsActions,
) {
    val colors = GoatTheme.colors
    val connectedEnvs = snapshot.environments.filter { it.connected }
    val controller = viewModel.beta16

    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(controller, lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) controller.clearSensitiveDrafts()
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            controller.clearSensitiveDrafts()
        }
    }

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        if (liveVoiceByokAvailable(snapshot)) {
            item(key = "live-voice-byok") {
                SettingsLiveVoiceByokSection(
                    environments = connectedEnvs,
                    controller = controller,
                )
            }
        }
        renderedSections(page, actions).forEach { (section, controls) ->
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    section.title?.let {
                        Text(
                            localizedSettingsText(it),
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(horizontal = 8.dp),
                        )
                    }
                    if (controls.isNotEmpty()) {
                        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
                            Column {
                                controls.forEachIndexed { index, control ->
                                    if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                                    SettingsControlRowBridge(control, section.title, viewModel, actions)
                                }
                            }
                        }
                    }
                    section.footer?.let {
                        Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SettingsLiveVoiceByokSection(
    environments: List<SettingsEnvironment>,
    controller: SettingsBeta16Controller,
) {
    val colors = GoatTheme.colors
    val state by controller.state.collectAsStateWithLifecycle()
    val activeEnv = environments.firstOrNull { it.id == state.liveVoiceEnvironmentId } ?: environments.firstOrNull() ?: return

    LaunchedEffect(activeEnv.id) {
        if (state.liveVoiceEnvironmentId != activeEnv.id || state.liveVoiceConfig == null) {
            controller.loadLiveVoiceByok(activeEnv.id)
        }
    }

    val config = state.liveVoiceConfig
    val settings = config?.settings ?: LiveVoiceSettings()
    val providers = config?.providers.orEmpty()
    val busy = state.liveVoiceBusy

    fun isReady(provider: LiveVoiceByokProvider): Boolean =
        providers.any { it.provider == provider && it.ready }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = localizedSettingsText(LiveVoiceByokCodec.SECTION_TITLE),
                style = MaterialTheme.typography.labelLarge,
                color = colors.foregroundMuted,
            )
            TextButton(
                onClick = { controller.loadLiveVoiceByok(activeEnv.id) },
                enabled = !state.liveVoiceLoading && !busy,
            ) {
                Text(localizedSettingsText(if (state.liveVoiceLoading) "Checking\u2026" else "Refresh"), color = colors.foreground)
            }
        }

        Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection)) {
            Column(Modifier.fillMaxWidth()) {
                if (environments.size > 1) {
                    Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(localizedSettingsText("Connected computer"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            environments.forEach { env ->
                                FilterChip(
                                    selected = env.id == activeEnv.id,
                                    onClick = { controller.loadLiveVoiceByok(env.id) },
                                    enabled = !busy,
                                    label = { Text(env.label) },
                                )
                            }
                        }
                    }
                    HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                }

                Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(localizedSettingsText("Hearing (speech-to-text)"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            LiveVoiceHearingProvider.entries.forEach { opt ->
                                val byok = opt.byokProvider()
                                val enabled = !busy && config != null && (byok == null || isReady(byok))
                                FilterChip(
                                    selected = settings.hearingProvider == opt,
                                    onClick = { controller.updateByokSettings(settings.copy(hearingProvider = opt)) },
                                    enabled = enabled,
                                    label = { Text(localizedSettingsText(opt.displayLabel)) },
                                )
                            }
                        }
                    }
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(localizedSettingsText("Speaking (text-to-speech)"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            LiveVoiceSpeakingProvider.entries.forEach { opt ->
                                val byok = opt.byokProvider()
                                val enabled = !busy && config != null && (byok == null || isReady(byok))
                                FilterChip(
                                    selected = settings.speakingProvider == opt,
                                    onClick = { controller.updateByokSettings(settings.copy(speakingProvider = opt)) },
                                    enabled = enabled,
                                    label = { Text(localizedSettingsText(opt.displayLabel)) },
                                )
                            }
                        }
                    }
                }

                providers.forEach { entry ->
                    HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    val isEditing = state.liveVoiceEditingProvider == entry.provider
                    val account = entry.provider == LiveVoiceByokProvider.ELEVENLABS
                    val voices = if (account) state.liveVoiceExtraVoices[entry.provider].orEmpty() else entry.voices
                    val saved = settings.voices[entry.provider.wire].orEmpty()
                    val selectedVoice = if (account || voices.any { it.id == saved }) saved else entry.defaultVoice
                    fun selectVoice(id: String) {
                        val key = entry.provider.wire
                        val next = if (id.isEmpty()) settings.voices - key else settings.voices + (key to id)
                        controller.updateByokSettings(settings.copy(voices = next))
                    }
                    val rowError = state.liveVoiceProviderErrors[entry.provider]

                    Column(
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(entry.label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                Text(localizedSettingsText(entry.keySource.statusLabel), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            }
                            if (!isEditing) {
                                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                    OutlinedButton(
                                        onClick = { controller.beginEditingByokKey(entry.provider) },
                                        enabled = !busy,
                                    ) {
                                        Text(localizedSettingsText(if (entry.hasStoredKey) "Replace key" else "Add key"))
                                    }
                                    if (entry.hasStoredKey) {
                                        TextButton(
                                            onClick = { controller.removeByokKey(entry.provider) },
                                            enabled = !busy,
                                        ) {
                                            Text(localizedSettingsText("Remove"), color = colors.danger)
                                        }
                                    }
                                }
                            }
                        }

                        if (isEditing) {
                            OutlinedTextField(
                                value = state.liveVoiceDraftKey,
                                onValueChange = controller::updateByokDraftKey,
                                placeholder = { Text(localizedSettingsText("Enter API key")) },
                                singleLine = true,
                                enabled = !busy,
                                visualTransformation = PasswordVisualTransformation(),
                                keyboardOptions = KeyboardOptions(
                                    keyboardType = KeyboardType.Password,
                                    autoCorrectEnabled = false,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                OutlinedButton(onClick = controller::saveByokKey, enabled = !busy) {
                                    Text(localizedSettingsText("Save key"))
                                }
                                TextButton(onClick = controller::cancelEditingByokKey, enabled = !busy) {
                                    Text(localizedSettingsText("Cancel"), color = colors.foregroundMuted)
                                }
                            }
                        }

                        if (voices.isNotEmpty() || (account && (entry.ready || saved.isNotEmpty()))) {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(localizedSettingsText("Voice"), style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                                    if (account && entry.ready) {
                                        TextButton(
                                            onClick = { controller.refreshByokVoices(entry.provider) },
                                            enabled = !busy,
                                        ) {
                                            Text(localizedSettingsText("Load voices"), color = colors.foreground)
                                        }
                                    }
                                }
                                if (account) {
                                    var draft by remember(state.liveVoiceEnvironmentId, saved) { mutableStateOf(saved) }
                                    OutlinedTextField(
                                        value = draft,
                                        onValueChange = { draft = it },
                                        singleLine = true,
                                        enabled = !busy,
                                        label = { Text(localizedSettingsText("Voice") + " ID") },
                                        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                                        trailingIcon = {
                                            if (draft.trim() != saved) {
                                                TextButton(onClick = { selectVoice(draft.trim()) }, enabled = !busy) {
                                                    Text(localizedSettingsText("Save"))
                                                }
                                            }
                                        },
                                        modifier = Modifier.fillMaxWidth(),
                                    )
                                }
                                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                    voices.forEach { voice ->
                                        FilterChip(
                                            selected = voice.id == selectedVoice,
                                            onClick = { selectVoice(voice.id) },
                                            enabled = !busy,
                                            label = { Text(voice.name) },
                                        )
                                    }
                                }
                            }
                        }

                        if (!rowError.isNullOrBlank()) {
                            Text(
                                text = localizedSettingsText(rowError),
                                color = colors.danger,
                                style = MaterialTheme.typography.bodySmall,
                                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                            )
                        }
                    }
                }
            }
        }

        Text(
            text = localizedSettingsText(LiveVoiceByokCodec.VAULT_FOOTER),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp),
        )

        state.liveVoiceError?.let { err ->
            Text(
                text = localizedSettingsText(err),
                color = colors.danger,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(horizontal = 8.dp).semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
    }
}
