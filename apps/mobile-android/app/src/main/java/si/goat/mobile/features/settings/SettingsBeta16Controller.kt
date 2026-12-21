package si.goat.mobile.features.settings

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.pages.LiveVoiceByokConfigSnapshot
import si.goat.mobile.features.settings.pages.LiveVoiceByokProvider
import si.goat.mobile.features.settings.pages.LiveVoiceSettings
import si.goat.mobile.features.settings.pages.LiveVoiceVoiceOption
import si.goat.mobile.features.settings.pages.ServerControlsComputerUseReadiness
import si.goat.mobile.features.settings.pages.ServerControlsPatch
import si.goat.mobile.features.settings.pages.ServerControlsWireCodec
import si.goat.mobile.features.settings.pages.SettingsSkillRecord
import si.goat.mobile.features.settings.pages.SettingsSkillsScopeFilter

data class SettingsBeta16UiState(
    // S5-01 Live Voice (BYOK)
    val liveVoiceEnvironmentId: String? = null,
    val liveVoiceConfig: LiveVoiceByokConfigSnapshot? = null,
    val liveVoiceLoading: Boolean = false,
    val liveVoiceBusy: Boolean = false,
    val liveVoiceError: String? = null,
    val liveVoiceExtraVoices: Map<LiveVoiceByokProvider, List<LiveVoiceVoiceOption>> = emptyMap(),
    val liveVoiceEditingProvider: LiveVoiceByokProvider? = null,
    val liveVoiceDraftKey: String = "",
    val liveVoiceProviderErrors: Map<LiveVoiceByokProvider, String> = emptyMap(),
    // S5-04 Server Controls + Computer Use + Strict Input Guards (read-only)
    val serverControlsEnvironmentId: String? = null,
    val serverControls: SettingsServerControls? = null,
    val serverControlsLoading: Boolean = false,
    val serverControlsSaving: Boolean = false,
    val serverControlsError: String? = null,
    val computerUseReadiness: ServerControlsComputerUseReadiness? = null,
    // P1 Built-in & Global Skills
    val skillsEnvironmentId: String? = null,
    val globalSkillsDir: String = "",
    val allSkills: List<SettingsSkillRecord> = emptyList(),
    val skillsLoading: Boolean = false,
    val skillsLoaded: Boolean = false,
    val skillsError: String? = null,
    val skillsScopeFilter: SettingsSkillsScopeFilter = SettingsSkillsScopeFilter.ALL,
    val skillsSearchQuery: String = "",
    val inspectedSkill: SettingsSkillRecord? = null,
)

/**
 * State controller for Beta 16 Settings surfaces (`S5-01` Live Voice BYOK, `S5-04` Server Controls
 * + Computer Use + Read-Only Strict Input Guards, `P1` Built-in & Global Skills).
 * Enforces generation fencing against stale async responses and immediate wiping of ephemeral
 * plaintext BYOK API key drafts on save, cancel, environment switch, or clear.
 */
class SettingsBeta16Controller(
    private val service: SettingsSuiteService,
    private val scope: CoroutineScope,
    private val onServerControlsCommitted: (SettingsServerControls) -> Unit = {},
) {
    private val beta16Service: SettingsBeta16Service? get() = service as? SettingsBeta16Service
    private val _state = MutableStateFlow(SettingsBeta16UiState())
    val state: StateFlow<SettingsBeta16UiState> = _state.asStateFlow()

    private var voiceEnvGen = 0L
    private var voiceLoadGen = 0L
    private var serverLoadGen = 0L
    private var skillsLoadGen = 0L

    // ---- S5-01: Live Voice BYOK ----

    fun loadLiveVoiceByok(environmentId: String) {
        if (environmentId.isBlank()) return
        val envChanged = _state.value.liveVoiceEnvironmentId != environmentId
        if (envChanged) {
            voiceEnvGen += 1L
        }
        val envGen = voiceEnvGen
        val loadGen = ++voiceLoadGen
        _state.update { current ->
            current.copy(
                liveVoiceEnvironmentId = environmentId,
                liveVoiceConfig = if (envChanged) null else current.liveVoiceConfig,
                liveVoiceExtraVoices = if (envChanged) emptyMap() else current.liveVoiceExtraVoices,
                liveVoiceEditingProvider = if (envChanged) null else current.liveVoiceEditingProvider,
                liveVoiceDraftKey = if (envChanged) "" else current.liveVoiceDraftKey,
                liveVoiceProviderErrors = if (envChanged) emptyMap() else current.liveVoiceProviderErrors,
                liveVoiceLoading = true,
                liveVoiceError = null,
            )
        }
        val svc = beta16Service ?: run {
            _state.update { it.copy(liveVoiceLoading = false, liveVoiceError = "Live Voice BYOK is unavailable.") }
            return
        }
        scope.launch {
            when (val res = svc.fetchLiveVoiceByokProviders(environmentId)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen && loadGen == voiceLoadGen) {
                    _state.update { it.copy(liveVoiceConfig = res.value, liveVoiceLoading = false, liveVoiceError = null) }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen && loadGen == voiceLoadGen) {
                    _state.update {
                        it.copy(
                            liveVoiceLoading = false,
                            liveVoiceError = res.error.message.ifBlank { "Could not load Live Voice providers." },
                        )
                    }
                }
            }
        }
    }

    fun beginEditingByokKey(provider: LiveVoiceByokProvider) {
        _state.update { current ->
            current.copy(
                liveVoiceEditingProvider = provider,
                liveVoiceDraftKey = "",
                liveVoiceProviderErrors = current.liveVoiceProviderErrors - provider,
            )
        }
    }

    fun updateByokDraftKey(value: String) {
        _state.update { it.copy(liveVoiceDraftKey = value) }
    }

    fun cancelEditingByokKey() {
        _state.update { current ->
            val editing = current.liveVoiceEditingProvider
            current.copy(
                liveVoiceEditingProvider = null,
                liveVoiceDraftKey = "",
                liveVoiceProviderErrors = if (editing != null) current.liveVoiceProviderErrors - editing else current.liveVoiceProviderErrors,
            )
        }
    }

    fun clearSensitiveDrafts() {
        _state.update { it.copy(liveVoiceEditingProvider = null, liveVoiceDraftKey = "") }
    }

    fun saveByokKey() {
        val snap = _state.value
        val provider = snap.liveVoiceEditingProvider ?: return
        val envId = snap.liveVoiceEnvironmentId ?: return
        val trimmed = snap.liveVoiceDraftKey.trim()
        if (trimmed.isEmpty()) {
            _state.update {
                it.copy(liveVoiceProviderErrors = it.liveVoiceProviderErrors + (provider to "Enter an API key before saving."))
            }
            return
        }
        val svc = beta16Service ?: return
        val envGen = voiceEnvGen
        // Wipe plaintext draft from state immediately before awaiting network round-trip.
        _state.update {
            it.copy(
                liveVoiceBusy = true,
                liveVoiceDraftKey = "",
                liveVoiceError = null,
                liveVoiceProviderErrors = it.liveVoiceProviderErrors - provider,
            )
        }
        scope.launch {
            when (val res = svc.saveLiveVoiceByokProviderKey(envId, provider, trimmed)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen) {
                    _state.update {
                        it.copy(
                            liveVoiceConfig = res.value,
                            liveVoiceBusy = false,
                            liveVoiceEditingProvider = null,
                            liveVoiceDraftKey = "",
                            liveVoiceProviderErrors = it.liveVoiceProviderErrors - provider,
                        )
                    }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen) {
                    _state.update {
                        it.copy(
                            liveVoiceBusy = false,
                            liveVoiceDraftKey = "",
                            liveVoiceProviderErrors = it.liveVoiceProviderErrors + (
                                provider to res.error.message.ifBlank { "Could not save API key." }
                            ),
                        )
                    }
                }
            }
        }
    }

    fun removeByokKey(provider: LiveVoiceByokProvider) {
        val envId = _state.value.liveVoiceEnvironmentId ?: return
        val svc = beta16Service ?: return
        val envGen = voiceEnvGen
        _state.update {
            it.copy(
                liveVoiceBusy = true,
                liveVoiceError = null,
                liveVoiceProviderErrors = it.liveVoiceProviderErrors - provider,
            )
        }
        scope.launch {
            when (val res = svc.removeLiveVoiceByokProviderKey(envId, provider)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen) {
                    _state.update { it.copy(liveVoiceConfig = res.value, liveVoiceBusy = false) }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen) {
                    _state.update {
                        it.copy(
                            liveVoiceBusy = false,
                            liveVoiceProviderErrors = it.liveVoiceProviderErrors + (
                                provider to res.error.message.ifBlank { "Could not remove API key." }
                            ),
                        )
                    }
                }
            }
        }
    }

    fun updateByokSettings(next: LiveVoiceSettings) {
        val envId = _state.value.liveVoiceEnvironmentId ?: return
        val svc = beta16Service ?: return
        val envGen = voiceEnvGen
        _state.update { it.copy(liveVoiceBusy = true, liveVoiceError = null) }
        scope.launch {
            when (val res = svc.updateLiveVoiceByokSettings(envId, next)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen) {
                    _state.update { it.copy(liveVoiceConfig = res.value, liveVoiceBusy = false) }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen) {
                    _state.update {
                        it.copy(
                            liveVoiceBusy = false,
                            liveVoiceError = res.error.message.ifBlank { "Could not save Live Voice settings." },
                        )
                    }
                }
            }
        }
    }

    fun refreshByokVoices(provider: LiveVoiceByokProvider) {
        val envId = _state.value.liveVoiceEnvironmentId ?: return
        val svc = beta16Service ?: return
        val envGen = voiceEnvGen
        _state.update { it.copy(liveVoiceBusy = true, liveVoiceError = null) }
        scope.launch {
            when (val res = svc.fetchLiveVoiceByokProviderVoices(envId, provider)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen) {
                    _state.update {
                        it.copy(
                            liveVoiceBusy = false,
                            liveVoiceExtraVoices = if (res.value.isNotEmpty()) {
                                it.liveVoiceExtraVoices + (provider to res.value)
                            } else {
                                it.liveVoiceExtraVoices
                            },
                        )
                    }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen) {
                    _state.update {
                        it.copy(
                            liveVoiceBusy = false,
                            liveVoiceError = res.error.message.ifBlank { "Could not load voices." },
                        )
                    }
                }
            }
        }
    }

    // ---- S5-04: Writable Server Controls + Computer Use ----

    fun loadServerControls(environmentId: String) {
        if (environmentId.isBlank()) return
        val gen = ++serverLoadGen
        _state.update {
            it.copy(
                serverControlsEnvironmentId = environmentId,
                serverControlsLoading = true,
                serverControlsError = null,
            )
        }
        val svc = beta16Service ?: run {
            _state.update { it.copy(serverControlsLoading = false) }
            return
        }
        scope.launch {
            val loaded = svc.loadServerControls(environmentId)
            val readiness = svc.loadComputerUseReadiness(environmentId)
            if (gen != serverLoadGen) return@launch
            when (loaded) {
                is M4CResult.Success -> {
                    _state.update {
                        it.copy(
                            serverControls = loaded.value,
                            serverControlsLoading = false,
                            serverControlsError = null,
                            computerUseReadiness = (readiness as? M4CResult.Success)?.value ?: it.computerUseReadiness,
                        )
                    }
                    onServerControlsCommitted(loaded.value)
                }
                is M4CResult.Failure -> _state.update {
                    it.copy(
                        serverControlsLoading = false,
                        serverControlsError = loaded.error.message.ifBlank { "Could not load server controls." },
                    )
                }
            }
        }
    }

    fun updateServerControls(environmentId: String, patch: ServerControlsPatch) {
        if (environmentId.isBlank() || patch.isEmpty()) return
        val svc = beta16Service ?: return
        val previous = _state.value.serverControls ?: SettingsServerControls()
        val optimistic = ServerControlsWireCodec.applyPatch(previous, patch)
        _state.update {
            it.copy(
                serverControlsEnvironmentId = environmentId,
                serverControls = optimistic,
                serverControlsSaving = true,
                serverControlsError = null,
            )
        }
        scope.launch {
            when (val res = svc.updateServerControls(environmentId, patch)) {
                is M4CResult.Success -> {
                    _state.update {
                        it.copy(
                            serverControls = res.value,
                            serverControlsSaving = false,
                            serverControlsError = null,
                        )
                    }
                    onServerControlsCommitted(res.value)
                }
                is M4CResult.Failure -> {
                    _state.update {
                        it.copy(
                            serverControls = previous,
                            serverControlsSaving = false,
                            serverControlsError = res.error.message.ifBlank { "Could not save host setting." },
                        )
                    }
                }
            }
        }
    }

    fun stopComputerUse(environmentId: String) {
        if (environmentId.isBlank()) return
        _state.update { it.copy(serverControlsSaving = true, serverControlsError = null) }
        scope.launch {
            when (val res = service.stopComputerUse(environmentId, "Stopped from mobile Settings")) {
                is M4CResult.Success -> _state.update { current ->
                    val prev = current.computerUseReadiness ?: ServerControlsComputerUseReadiness("Computer Use is paused.")
                    current.copy(
                        serverControlsSaving = false,
                        computerUseReadiness = prev.copy(emergencyStopped = res.value.emergencyStopped),
                    )
                }
                is M4CResult.Failure -> _state.update {
                    it.copy(serverControlsSaving = false, serverControlsError = res.error.message)
                }
            }
        }
    }

    fun resumeComputerUse(environmentId: String) {
        if (environmentId.isBlank()) return
        _state.update { it.copy(serverControlsSaving = true, serverControlsError = null) }
        scope.launch {
            when (val res = service.resumeComputerUse(environmentId)) {
                is M4CResult.Success -> _state.update { current ->
                    val prev = current.computerUseReadiness ?: ServerControlsComputerUseReadiness("Computer Use is ready.")
                    current.copy(
                        serverControlsSaving = false,
                        computerUseReadiness = prev.copy(emergencyStopped = res.value.emergencyStopped),
                    )
                }
                is M4CResult.Failure -> _state.update {
                    it.copy(serverControlsSaving = false, serverControlsError = res.error.message)
                }
            }
        }
    }

    // ---- P1: Built-in & Global Skills ----

    fun loadSkills(environmentId: String) {
        if (environmentId.isBlank()) return
        val gen = ++skillsLoadGen
        _state.update {
            it.copy(
                skillsEnvironmentId = environmentId,
                skillsLoading = true,
                skillsError = null,
            )
        }
        val svc = beta16Service ?: run {
            _state.update { it.copy(skillsLoading = false, skillsLoaded = true) }
            return
        }
        scope.launch {
            when (val res = svc.loadGlobalAndBuiltInSkills(environmentId)) {
                is M4CResult.Success -> if (gen == skillsLoadGen) {
                    _state.update {
                        it.copy(
                            globalSkillsDir = res.value.globalSkillsDir,
                            allSkills = res.value.skills,
                            skillsLoading = false,
                            skillsLoaded = true,
                            skillsError = null,
                        )
                    }
                }
                is M4CResult.Failure -> if (gen == skillsLoadGen) {
                    _state.update {
                        it.copy(
                            skillsLoading = false,
                            skillsLoaded = true,
                            skillsError = res.error.message.ifBlank { "Could not load skills." },
                        )
                    }
                }
            }
        }
    }

    fun setSkillsScopeFilter(filter: SettingsSkillsScopeFilter) {
        _state.update { it.copy(skillsScopeFilter = filter) }
    }

    fun setSkillsSearchQuery(query: String) {
        _state.update { it.copy(skillsSearchQuery = query) }
    }

    fun inspectSkill(skill: SettingsSkillRecord?) {
        _state.update { it.copy(inspectedSkill = skill) }
    }

    fun filteredSkills(snapshot: SettingsBeta16UiState = _state.value): List<SettingsSkillRecord> {
        val scoped = when (snapshot.skillsScopeFilter) {
            SettingsSkillsScopeFilter.ALL -> snapshot.allSkills
            SettingsSkillsScopeFilter.BUILT_IN -> snapshot.allSkills.filter { it.isBuiltIn }
            SettingsSkillsScopeFilter.GLOBAL -> snapshot.allSkills.filter { !it.isBuiltIn }
        }
        val q = snapshot.skillsSearchQuery.trim()
        if (q.isEmpty()) return scoped
        return scoped.filter { skill ->
            skill.displayName.contains(q, ignoreCase = true) ||
                skill.name.contains(q, ignoreCase = true) ||
                skill.description.contains(q, ignoreCase = true) ||
                skill.scope.contains(q, ignoreCase = true) ||
                (skill.path?.contains(q, ignoreCase = true) == true)
        }
    }

    fun toggleSkill(skillName: String, isBuiltIn: Boolean, enabled: Boolean) {
        val current = _state.value
        val envId = current.skillsEnvironmentId ?: current.serverControlsEnvironmentId ?: return
        val svc = beta16Service ?: return
        val previousSkills = current.allSkills
        val previousControls = current.serverControls ?: SettingsServerControls()

        val nextSkills = previousSkills.map { skill ->
            if (skill.name == skillName && skill.isBuiltIn == isBuiltIn) skill.copy(enabled = enabled) else skill
        }
        val nextPatch = if (isBuiltIn) {
            val baseDisabled = previousControls.disabledBuiltInSkills.toMutableSet()
            if (enabled) baseDisabled.remove(skillName) else baseDisabled.add(skillName)
            ServerControlsPatch(disabledBuiltInSkills = baseDisabled.sorted())
        } else {
            val baseDisabled = previousControls.disabledGlobalSkills.toMutableSet()
            if (enabled) baseDisabled.remove(skillName) else baseDisabled.add(skillName)
            ServerControlsPatch(disabledGlobalSkills = baseDisabled.sorted())
        }
        _state.update {
            it.copy(
                allSkills = nextSkills,
                serverControls = ServerControlsWireCodec.applyPatch(previousControls, nextPatch),
                skillsError = null,
            )
        }
        scope.launch {
            when (val res = svc.updateServerControls(envId, nextPatch)) {
                is M4CResult.Success -> {
                    _state.update { it.copy(serverControls = res.value, skillsError = null) }
                    onServerControlsCommitted(res.value)
                }
                is M4CResult.Failure -> {
                    _state.update {
                        it.copy(
                            allSkills = previousSkills,
                            serverControls = previousControls,
                            skillsError = res.error.message.ifBlank { "Could not update skill state." },
                        )
                    }
                }
            }
        }
    }
}
