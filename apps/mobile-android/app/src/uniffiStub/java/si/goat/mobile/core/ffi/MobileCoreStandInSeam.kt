package si.goat.mobile.core.ffi

import si.goat.mobile.core.auth.FfiCloudAuthConfig
import si.goat.mobile.core.auth.RustCloudAuthManagerBinding
import si.goat.mobile.core.auth.RustDpopSignerBridge
import si.goat.mobile.core.auth.RustSecretStoreBridge
import si.goat.mobile.features.settings.FallbackDiagnosticsRedactor
import si.goat.mobile.features.settings.RustPreferencesStoreBinding
import si.goat.mobile.features.settings.StandInPreferencesStore
import si.goat.mobile.features.settings.RustSettingsSuiteStoreBinding
import si.goat.mobile.features.settings.StandInSettingsStore
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.createFallbackSupervisorBinding
import si.goat.mobile.core.auth.StandInCloudAuth

internal object MobileCoreStandInSeam {
    fun createSupervisor(config: SupervisorFleetConfig): SupervisorFleetBinding = createFallbackSupervisorBinding(config)

    fun openCloudAuth(secretStore: RustSecretStoreBridge, dpopSigner: RustDpopSignerBridge, config: FfiCloudAuthConfig): RustCloudAuthManagerBinding =
        StandInCloudAuth.JvmTestCloudAuthFallback(secretStore, dpopSigner, config)

    fun redactDiagnosticsText(text: String): String = FallbackDiagnosticsRedactor.redactDiagnosticsText(text)
    fun redactDiagnosticsJson(rawJson: String): String = FallbackDiagnosticsRedactor.redactDiagnosticsJson(rawJson)

    fun openPreferencesStore(rawJson: String?): RustPreferencesStoreBinding = StandInPreferencesStore.FallbackPreferencesStoreBinding(rawJson)

    fun openSettingsStore(): RustSettingsSuiteStoreBinding = StandInSettingsStore.FallbackSettingsSuiteStoreBinding()

}
