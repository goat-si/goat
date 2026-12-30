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
 * Enforces strict environment/load/mutation generation fencing, busy locks, optimistic rollback,
 * and immediate wiping of ephemeral plaintext BYOK API key drafts on save, cancel, background, or
 * environment switch.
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
    private var voiceMutationGen = 0L

    private var serverEnvGen = 0L
    private var serverLoadGen = 0L
    private var serverMutationGen = 0L

    private var skillsEnvGen = 0L
    private var skillsLoadGen = 0L

    // ---- S5-01: Live Voice BYOK ----

    fun loadLiveVoiceByok(environmentId: String) {
        if (environmentId.isBlank()) return
        val envChanged = _state.value.liveVoiceEnvironmentId != environmentId
        if (envChanged) {
            voiceEnvGen += 1L
            voiceMutationGen += 1L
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
                liveVoiceBusy = if (envChanged) false else current.liveVoiceBusy,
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
        if (_state.value.liveVoiceBusy) return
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
        if (snap.liveVoiceBusy) return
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
        voiceLoadGen += 1L
        val mutGen = ++voiceMutationGen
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
                is M4CResult.Success -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
                    _state.update {
                        it.copy(
                            liveVoiceConfig = res.value,
                            liveVoiceBusy = false,
                            liveVoiceLoading = false,
                            liveVoiceEditingProvider = null,
                            liveVoiceExtraVoices = it.liveVoiceExtraVoices - provider,
                            liveVoiceDraftKey = "",
                            liveVoiceProviderErrors = it.liveVoiceProviderErrors - provider,
                        )
                    }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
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
        if (_state.value.liveVoiceBusy) return
        val envId = _state.value.liveVoiceEnvironmentId ?: return
        val svc = beta16Service ?: return
        val envGen = voiceEnvGen
        voiceLoadGen += 1L
        val mutGen = ++voiceMutationGen
        _state.update {
            it.copy(
                liveVoiceBusy = true,
                liveVoiceError = null,
                liveVoiceProviderErrors = it.liveVoiceProviderErrors - provider,
            )
        }
        scope.launch {
            when (val res = svc.removeLiveVoiceByokProviderKey(envId, provider)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
                    _state.update {
                        it.copy(
                            liveVoiceConfig = res.value,
                            liveVoiceExtraVoices = it.liveVoiceExtraVoices - provider,
                            liveVoiceBusy = false,
                            liveVoiceLoading = false,
                        )
                    }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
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
        if (_state.value.liveVoiceBusy) return
        val envId = _state.value.liveVoiceEnvironmentId ?: return
        val svc = beta16Service ?: return
        val envGen = voiceEnvGen
        voiceLoadGen += 1L
        val mutGen = ++voiceMutationGen
        _state.update { it.copy(liveVoiceBusy = true, liveVoiceError = null) }
        scope.launch {
            when (val res = svc.updateLiveVoiceByokSettings(envId, next)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
                    _state.update { it.copy(liveVoiceConfig = res.value, liveVoiceBusy = false, liveVoiceLoading = false) }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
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
        if (_state.value.liveVoiceBusy) return
        val envId = _state.value.liveVoiceEnvironmentId ?: return
        val svc = beta16Service ?: return
        val envGen = voiceEnvGen
        val mutGen = ++voiceMutationGen
        _state.update { it.copy(liveVoiceBusy = true, liveVoiceError = null, liveVoiceExtraVoices = it.liveVoiceExtraVoices - provider) }
        scope.launch {
            when (val res = svc.fetchLiveVoiceByokProviderVoices(envId, provider)) {
                is M4CResult.Success -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
                    _state.update {
                        it.copy(
                            liveVoiceBusy = false,
                            liveVoiceExtraVoices = it.liveVoiceExtraVoices + (provider to res.value),
                            liveVoiceError = if (res.value.isEmpty()) "Could not load voices." else null,
                        )
                    }
                }
                is M4CResult.Failure -> if (envGen == voiceEnvGen && mutGen == voiceMutationGen) {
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

    fun loadServerControls(environmentId: String, includeSkills: Boolean = false) {
        if (environmentId.isBlank()) return
        val envChanged = _state.value.serverControlsEnvironmentId != environmentId
        if (envChanged) {
            serverEnvGen += 1L
            serverMutationGen += 1L
        }
        val envGen = serverEnvGen
        val loadGen = ++serverLoadGen
        _state.update { current ->
            current.copy(
                serverControlsEnvironmentId = environmentId,
                serverControls = if (envChanged) null else current.serverControls,
                computerUseReadiness = if (envChanged) null else current.computerUseReadiness,
                serverControlsSaving = if (envChanged) false else current.serverControlsSaving,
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
            if (envGen != serverEnvGen || loadGen != serverLoadGen) return@launch
            when (loaded) {
                is M4CResult.Success -> {
                    val liveSkills = svc.cachedGlobalAndBuiltInSkills(environmentId)
                    _state.update { current ->
                        val syncedSkills = when {
                            liveSkills != null && includeSkills -> liveSkills.skills
                            current.skillsEnvironmentId == environmentId -> syncSkillsWithControls(current.allSkills, loaded.value)
                            else -> current.allSkills
                        }
                        current.copy(
                            serverControls = loaded.value,
                            serverControlsLoading = false,
                            serverControlsError = null,
                            computerUseReadiness = (readiness as? M4CResult.Success)?.value ?: current.computerUseReadiness,
                            skillsEnvironmentId = if (liveSkills != null && includeSkills) environmentId else current.skillsEnvironmentId,
                            globalSkillsDir = if (liveSkills != null && includeSkills) liveSkills.globalSkillsDir else current.globalSkillsDir,
                            allSkills = syncedSkills,
                            skillsLoaded = if (liveSkills != null && includeSkills) true else current.skillsLoaded,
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
        if (_state.value.serverControlsSaving) return
        val svc = beta16Service ?: return
        val envChanged = _state.value.serverControlsEnvironmentId != environmentId
        if (envChanged) {
            serverEnvGen += 1L
        }
        val envGen = serverEnvGen
        serverLoadGen += 1L
        val mutGen = ++serverMutationGen
        val previous = _state.value.serverControls ?: SettingsServerControls()
        val previousSkills = _state.value.allSkills
        val optimistic = ServerControlsWireCodec.applyPatch(previous, patch)
        val optimisticSkills = if (patch.disabledBuiltInSkills != null || patch.disabledGlobalSkills != null) {
            syncSkillsWithControls(previousSkills, optimistic)
        } else {
            previousSkills
        }
        _state.update {
            it.copy(
                serverControlsEnvironmentId = environmentId,
                serverControls = optimistic,
                allSkills = if (it.skillsEnvironmentId == environmentId) optimisticSkills else it.allSkills,
                serverControlsSaving = true,
                serverControlsError = null,
            )
        }
        scope.launch {
            when (val res = svc.updateServerControls(environmentId, patch)) {
                is M4CResult.Success -> if (envGen == serverEnvGen && mutGen == serverMutationGen) {
                    _state.update { current ->
                        current.copy(
                            serverControls = res.value,
                            allSkills = if (current.skillsEnvironmentId == environmentId) {
                                syncSkillsWithControls(current.allSkills, res.value)
                            } else current.allSkills,
                            serverControlsSaving = false,
                            serverControlsError = null,
                        )
                    }
                    onServerControlsCommitted(res.value)
                }
                is M4CResult.Failure -> if (envGen == serverEnvGen && mutGen == serverMutationGen) {
                    _state.update { current ->
                        current.copy(
                            serverControls = previous,
                            allSkills = if (current.skillsEnvironmentId == environmentId) previousSkills else current.allSkills,
                            serverControlsSaving = false,
                            serverControlsError = res.error.message.ifBlank { "Could not save host setting." },
                        )
                    }
                }
            }
        }
    }

    fun stopComputerUse(environmentId: String) {
        if (environmentId.isBlank() || _state.value.serverControlsSaving) return
        val envGen = serverEnvGen
        val mutGen = ++serverMutationGen
        _state.update { it.copy(serverControlsSaving = true, serverControlsError = null) }
        scope.launch {
            when (val res = service.stopComputerUse(environmentId, "Stopped from mobile Settings")) {
                is M4CResult.Success -> if (envGen == serverEnvGen && mutGen == serverMutationGen) {
                    _state.update { current ->
                        val prev = current.computerUseReadiness ?: ServerControlsComputerUseReadiness("Computer Use is paused.")
                        current.copy(
                            serverControlsSaving = false,
                            computerUseReadiness = prev.copy(emergencyStopped = res.value.emergencyStopped),
                        )
                    }
                }
                is M4CResult.Failure -> if (envGen == serverEnvGen && mutGen == serverMutationGen) {
                    _state.update {
                        it.copy(serverControlsSaving = false, serverControlsError = res.error.message)
                    }
                }
            }
        }
    }

    // ---- P1: Built-in & Global Skills ----

    fun loadSkills(environmentId: String) {
        if (environmentId.isBlank()) return
        val envChanged = _state.value.skillsEnvironmentId != environmentId
        if (envChanged) {
            skillsEnvGen += 1L
        }
        val envGen = skillsEnvGen
        val loadGen = ++skillsLoadGen
        _state.update { current ->
            current.copy(
                skillsEnvironmentId = environmentId,
                globalSkillsDir = if (envChanged) "" else current.globalSkillsDir,
                allSkills = if (envChanged) emptyList() else current.allSkills,
                skillsLoaded = if (envChanged) false else current.skillsLoaded,
                inspectedSkill = if (envChanged) null else current.inspectedSkill,
                serverControlsSaving = if (envChanged) false else current.serverControlsSaving,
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
                is M4CResult.Success -> if (envGen == skillsEnvGen && loadGen == skillsLoadGen) {
                    val disabledBuiltIn = res.value.skills.filter { it.isBuiltIn && !it.enabled }.map { it.name }.distinct().sorted()
                    val disabledGlobal = res.value.skills.filter { !it.isBuiltIn && !it.enabled }.map { it.name }.distinct().sorted()
                    _state.update { current ->
                        val syncedControls = if (current.serverControlsEnvironmentId == null || current.serverControlsEnvironmentId == environmentId) {
                            (current.serverControls ?: SettingsServerControls()).copy(
                                disabledBuiltInSkills = disabledBuiltIn,
                                disabledGlobalSkills = disabledGlobal,
                            )
                        } else {
                            current.serverControls
                        }
                        current.copy(
                            globalSkillsDir = res.value.globalSkillsDir,
                            allSkills = res.value.skills,
                            serverControls = syncedControls,
                            skillsLoading = false,
                            skillsLoaded = true,
                            skillsError = null,
                        )
                    }
                }
                is M4CResult.Failure -> if (envGen == skillsEnvGen && loadGen == skillsLoadGen) {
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
        if (current.serverControlsSaving) return
        val envId = current.skillsEnvironmentId ?: current.serverControlsEnvironmentId ?: return
        val svc = beta16Service ?: return

        val envGen = skillsEnvGen
        skillsLoadGen += 1L
        serverLoadGen += 1L
        val mutGen = ++serverMutationGen

        val previousSkills = current.allSkills
        val previousControls = current.serverControls ?: SettingsServerControls()

        val nextSkills = previousSkills.map { skill ->
            if (skill.name == skillName && skill.isBuiltIn == isBuiltIn) skill.copy(enabled = enabled) else skill
        }
        // Derive disabled list authoritatively from live `nextSkills` (plus any previously disabled
        // names not in `allSkills`) so toggling one skill never accidentally re-enables others.
        val nextPatch = if (isBuiltIn) {
            val fromSkills = nextSkills.filter { it.isBuiltIn && !it.enabled }.map { it.name }.toMutableSet()
            val knownBuiltIn = nextSkills.filter { it.isBuiltIn }.mapTo(HashSet()) { it.name }
            previousControls.disabledBuiltInSkills.filterTo(fromSkills) { it !in knownBuiltIn }
            if (enabled) fromSkills.remove(skillName) else fromSkills.add(skillName)
            ServerControlsPatch(disabledBuiltInSkills = fromSkills.sorted())
        } else {
            val fromSkills = nextSkills.filter { !it.isBuiltIn && !it.enabled }.map { it.name }.toMutableSet()
            val knownGlobal = nextSkills.filter { !it.isBuiltIn }.mapTo(HashSet()) { it.name }
            previousControls.disabledGlobalSkills.filterTo(fromSkills) { it !in knownGlobal }
            if (enabled) fromSkills.remove(skillName) else fromSkills.add(skillName)
            ServerControlsPatch(disabledGlobalSkills = fromSkills.sorted())
        }
        val optimisticControls = ServerControlsWireCodec.applyPatch(previousControls, nextPatch)
        _state.update {
            it.copy(
                allSkills = nextSkills,
                serverControls = optimisticControls,
                serverControlsSaving = true,
                skillsError = null,
            )
        }
        scope.launch {
            when (val res = svc.updateServerControls(envId, nextPatch)) {
                is M4CResult.Success -> if (envGen == skillsEnvGen && mutGen == serverMutationGen) {
                    _state.update { latest ->
                        latest.copy(
                            serverControls = res.value,
                            allSkills = syncSkillsWithControls(latest.allSkills, res.value),
                            serverControlsSaving = false,
                            skillsError = null,
                        )
                    }
                    onServerControlsCommitted(res.value)
                }
                is M4CResult.Failure -> if (envGen == skillsEnvGen && mutGen == serverMutationGen) {
                    _state.update { latest ->
                        latest.copy(
                            allSkills = previousSkills,
                            serverControls = previousControls,
                            serverControlsSaving = false,
                            skillsError = res.error.message.ifBlank { "Could not update skill state." },
                        )
                    }
                }
            }
        }
    }

    private fun syncSkillsWithControls(
        skills: List<SettingsSkillRecord>,
        controls: SettingsServerControls,
    ): List<SettingsSkillRecord> = skills.map { skill ->
        val disabled = if (skill.isBuiltIn) {
            skill.name in controls.disabledBuiltInSkills
        } else {
            skill.name in controls.disabledGlobalSkills
        }
        skill.copy(enabled = !disabled)
    }
}
