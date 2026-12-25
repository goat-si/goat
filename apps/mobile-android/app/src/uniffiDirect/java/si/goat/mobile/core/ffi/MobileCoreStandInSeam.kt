package si.goat.mobile.core.ffi

import si.goat.mobile.core.auth.UnavailableCloudAuth
import si.goat.mobile.core.auth.FfiCloudAuthConfig
import si.goat.mobile.core.auth.RustCloudAuthManagerBinding
import si.goat.mobile.core.auth.RustDpopSignerBridge
import si.goat.mobile.core.auth.RustSecretStoreBridge
import si.goat.mobile.features.settings.UnavailableDiagnosticsRedactor
import si.goat.mobile.features.settings.RustPreferencesStoreBinding
import si.goat.mobile.features.settings.UnavailablePreferencesStore
import si.goat.mobile.features.settings.RustSettingsSuiteStoreBinding
import si.goat.mobile.features.settings.UnavailableSettingsStore
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.UnavailableSupervisorFleetBinding
import si.goat.mobile.core.transport.PairingParseResult
import si.goat.mobile.core.transport.UnavailablePairingLinkParser

internal object MobileCoreStandInSeam {
    fun createSupervisor(config: SupervisorFleetConfig): SupervisorFleetBinding = UnavailableSupervisorFleetBinding

    fun parsePairingLink(rawInput: String, compiledRelays: List<String>, nowEpochSeconds: Long): PairingParseResult =
        UnavailablePairingLinkParser.parse()

    fun openCloudAuth(secretStore: RustSecretStoreBridge, dpopSigner: RustDpopSignerBridge, config: FfiCloudAuthConfig): RustCloudAuthManagerBinding =
        UnavailableCloudAuth.open()

    fun redactDiagnosticsText(text: String): String = UnavailableDiagnosticsRedactor.redactDiagnosticsText(text)
    fun redactDiagnosticsJson(rawJson: String): String = UnavailableDiagnosticsRedactor.redactDiagnosticsJson(rawJson)

    fun openPreferencesStore(rawJson: String?): RustPreferencesStoreBinding = UnavailablePreferencesStore(rawJson)

    fun openSettingsStore(): RustSettingsSuiteStoreBinding = UnavailableSettingsStore()

}
