package si.goat.mobile.features.settings

import si.goat.mobile.features.settings.pages.LiveVoiceByokConfigSnapshot
import si.goat.mobile.features.settings.pages.LiveVoiceByokProvider
import si.goat.mobile.features.settings.pages.LiveVoiceSettings
import si.goat.mobile.features.settings.pages.LiveVoiceVoiceOption
import si.goat.mobile.features.settings.pages.ServerControlsComputerUseReadiness
import si.goat.mobile.features.settings.pages.ServerControlsPatch
import si.goat.mobile.features.settings.pages.SettingsSkillsSnapshot

/**
 * Beta 16 Settings service seam (`S5-01` Live Voice BYOK, `S5-04` Writable Server Controls + CUA +
 * Read-Only Strict Input Guards, `P1` Built-in & Global Skills).
 * Implemented by both [LiveSettingsSuiteService] and [PreviewSettingsSuiteService] without bloating
 * [SettingsSuiteServices.kt] past the 800-line file ratchet.
 */
interface SettingsBeta16Service {
    suspend fun fetchLiveVoiceByokProviders(environmentId: String): M4CResult<LiveVoiceByokConfigSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("fetchLiveVoiceByokProviders"))

    suspend fun saveLiveVoiceByokProviderKey(
        environmentId: String,
        provider: LiveVoiceByokProvider,
        apiKey: String,
    ): M4CResult<LiveVoiceByokConfigSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("saveLiveVoiceByokProviderKey"))

    suspend fun removeLiveVoiceByokProviderKey(
        environmentId: String,
        provider: LiveVoiceByokProvider,
    ): M4CResult<LiveVoiceByokConfigSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("removeLiveVoiceByokProviderKey"))

    suspend fun updateLiveVoiceByokSettings(
        environmentId: String,
        settings: LiveVoiceSettings,
    ): M4CResult<LiveVoiceByokConfigSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateLiveVoiceByokSettings"))

    suspend fun fetchLiveVoiceByokProviderVoices(
        environmentId: String,
        provider: LiveVoiceByokProvider,
    ): M4CResult<List<LiveVoiceVoiceOption>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("fetchLiveVoiceByokProviderVoices"))

    suspend fun loadServerControls(environmentId: String): M4CResult<SettingsServerControls> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadServerControls"))

    suspend fun loadComputerUseReadiness(environmentId: String): M4CResult<ServerControlsComputerUseReadiness> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadComputerUseReadiness"))

    suspend fun updateServerControls(
        environmentId: String,
        patch: ServerControlsPatch,
    ): M4CResult<SettingsServerControls> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateServerControls"))

    suspend fun loadGlobalAndBuiltInSkills(environmentId: String): M4CResult<SettingsSkillsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadGlobalAndBuiltInSkills"))

    /** Returns the cached skills snapshot populated during [loadServerControls], if available. */
    fun cachedGlobalAndBuiltInSkills(environmentId: String): SettingsSkillsSnapshot? = null
}
