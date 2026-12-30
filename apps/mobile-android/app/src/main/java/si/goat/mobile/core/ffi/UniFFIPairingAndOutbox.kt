package si.goat.mobile.core.ffi

/**
 * Typed compile-time delegate for `PenPairingService` and `ComposerOutboxHandle` operations
 * backing [UniFFINativeClientBridge] with zero JVM reflection.
 */
internal class UniFFIPairingAndOutboxAdapter(
    private val session: NativeClientFfiSession,
) {
    fun compiledRelays(): List<String> = session.compiledRelays()
    fun newPenIdentity(): PenPhoneIdentityRecord = session.newPenIdentity()
    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord =
        session.identityFromNoiseKey(noiseKeyB64)
    fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord =
        session.pairOpen(dial, inviteSecretB64)
    fun pairRequest(
        pairingId: String,
        method: String,
        path: String,
        body: String,
        timeoutMs: Long,
    ): PenPairingHttpResponse = session.pairRequest(pairingId, method, path, body, timeoutMs)
    fun pairClose(pairingId: String) = session.pairClose(pairingId)

    fun startDeviceLogin(
        noiseKeyB64: String,
        loginUrl: String,
        provider: String,
        deviceName: String,
        timeoutMs: Long,
    ): String = session.startDeviceLogin(noiseKeyB64, loginUrl, provider, deviceName, timeoutMs)

    fun pollDeviceToken(
        noiseKeyB64: String,
        loginUrl: String,
        deviceCode: String,
        timeoutMs: Long,
    ): String = session.pollDeviceToken(noiseKeyB64, loginUrl, deviceCode, timeoutMs)

    fun requestAccountPhoneAdmit(
        dial: PenPairingDialRequest,
        assertionJson: String,
        deviceName: String,
        platform: String,
    ): String = session.requestAccountPhoneAdmit(dial, assertionJson, deviceName, platform)

    fun fetchAccountRoomKey(dial: PenPairingDialRequest): String =
        session.fetchAccountRoomKey(dial)

    fun pairReadFirstFrame(dial: PenPairingDialRequest, wsPath: String, timeoutMs: Long): String =
        session.pairReadFirstFrame(dial, wsPath, timeoutMs)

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
    ): Boolean = session.registerPushDevice(
        noiseKeyB64 = noiseKeyB64,
        baseUrl = baseUrl,
        accountId = accountId,
        deviceId = deviceId,
        platform = platform,
        pushToken = pushToken,
        environment = environment,
        entitlement = entitlement,
        timeoutMs = timeoutMs,
    )

    fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long,
    ) = session.unregisterPushDevice(noiseKeyB64, baseUrl, accountId, deviceId, entitlement, timeoutMs)

    fun enqueueOutboxMessage(
        entryId: String,
        clientRequestId: String,
        environmentId: String,
        threadId: String,
        payloadJson: String,
        nowMs: Long,
        kind: NativeOutboxKind,
    ): Boolean = session.enqueueOutboxMessage(entryId, clientRequestId, environmentId, threadId, payloadJson, nowMs, kind)

    fun takeReadyOutboxEntries(
        environmentId: String,
        socketGeneration: Long,
        nowMs: Long,
        maxEntries: Int,
    ): List<NativeOutboxEntryRecord> = session.takeReadyOutboxEntries(environmentId, socketGeneration, nowMs, maxEntries)

    fun onOutboxSocketReconnected(
        environmentId: String,
        newSocketGeneration: Long,
        nowMs: Long,
    ): List<NativeOutboxEntryRecord> = session.onOutboxSocketReconnected(environmentId, newSocketGeneration, nowMs)

    fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) =
        session.ackOutboxDelivered(clientRequestId, nowMs)

    fun recordOutboxFailure(
        clientRequestId: String,
        socketGeneration: Long,
        error: String,
        permanent: Boolean,
        nowMs: Long,
    ) = session.recordOutboxFailure(clientRequestId, socketGeneration, error, permanent, nowMs)

    fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean = session.retryOutboxEntry(entryId, nowMs)
    fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean = session.cancelOutboxEntry(entryId, nowMs)
    fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord> =
        session.listOutboxEntries(environmentId)
}
