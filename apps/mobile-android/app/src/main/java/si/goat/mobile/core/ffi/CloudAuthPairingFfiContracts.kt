package si.goat.mobile.core.ffi

/**
 * Pure-Kotlin callback & handle contracts for standalone Rust `PenPairingService`
 * (`crates/goat2-client-ffi/src/pen_pairing_ffi.rs`), shared by `uniffiDirect` and `uniffiStub`.
 */
interface RustPenAccountRoomEvents {
    fun onPresence(roomId: String, snapshotJson: String)
    fun onState(roomId: String, state: String)
    fun onError(roomId: String, message: String)
}

interface RustPenPairingServiceHandle : AutoCloseable {
    fun compiledRelays(): List<String>
    fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord
    fun pairRequest(
        pairingId: String,
        method: String,
        path: String,
        body: String,
        timeoutMs: Long,
    ): PenPairingHttpResponse
    fun pairClose(pairingId: String)
    fun pairProbe(dial: PenPairingDialRequest, wsPath: String): Boolean
    fun pairReadFirstFrame(dial: PenPairingDialRequest, wsPath: String, timeoutMs: Long): String
    fun startDeviceLogin(
        noiseKeyB64: String,
        loginUrl: String,
        provider: String,
        deviceName: String,
        timeoutMs: Long,
    ): String
    fun pollDeviceToken(
        noiseKeyB64: String,
        loginUrl: String,
        deviceCode: String,
        timeoutMs: Long,
    ): String
    fun requestAccountPhoneAdmit(
        dial: PenPairingDialRequest,
        assertionJson: String,
        deviceName: String,
        platform: String,
    ): String
    fun fetchAccountRoomKey(dial: PenPairingDialRequest): String
    fun subscribeAccountRoom(
        noiseKeyB64: String,
        accountId: String,
        roomKeyB64: String,
        relayUrl: String,
        entitlement: String,
        events: RustPenAccountRoomEvents,
    ): String
    fun updateAccountRoomNetworkState(roomId: String, state: String)
    fun stopAccountRoom(roomId: String)
    fun registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: Long,
    ): Boolean
    fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long,
    )
    fun shutdown()
    override fun close() = shutdown()
}
