package si.goat.mobile.core.ffi

/** Without the generated bindings nothing is ever sealed and no computer can be checked. */
internal object DirectSecretSealUniFfi : SecretSealBridge {
    override fun pinIsValid(pin: MachineKeys, provenance: PinProvenance, target: MachineKeys, hub: MachineKeys?): Boolean = false

    override fun verifyOffer(check: OfferCheck): CheckedOffer = throw SecretSealException(SecretSealException.UNAVAILABLE)

    override fun startCheck(
        opening: CheckOpening, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Long,
    ): PhoneCheckRun = throw SecretSealException(SecretSealException.UNAVAILABLE)
}
