package si.goat.mobile.core.ffi

import si.goat.mobile.core.auth.FfiCloudAuthConfig
import si.goat.mobile.core.auth.RustCloudAuthManagerBinding
import si.goat.mobile.core.auth.RustDpopSignerBridge
import si.goat.mobile.core.auth.RustSecretStoreBridge
import si.goat.mobile.core.transport.PenChannel

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectCloudAuthUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun defaultCloudAuthConfig(): FfiCloudAuthConfig? = null

    fun openCloudAuthManager(
        secretStore: RustSecretStoreBridge,
        dpopSigner: RustDpopSignerBridge,
        config: FfiCloudAuthConfig = FfiCloudAuthConfig(),
    ): RustCloudAuthManagerBinding? = null

    fun parsePairingLinkJson(rawInput: String, optionsJson: String? = null): String? = null

    fun newPenIdentity(): PenPhoneIdentityRecord? = null

    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord? = null

    fun createPenPairingService(penChannel: PenChannel): RustPenPairingServiceHandle? = null
}
