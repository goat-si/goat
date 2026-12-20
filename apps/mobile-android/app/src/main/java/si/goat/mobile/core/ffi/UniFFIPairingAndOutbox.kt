package si.goat.mobile.core.ffi

import si.goat.mobile.core.ffi.UniFFINativeClientParsers.parseOutboxEntry
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.constructRecord
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.enumConstant
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeInstance
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.invokeStatic
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readBoolean
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readInt
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readNullableString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.readString
import si.goat.mobile.core.ffi.UniFFIReflectionSupport.requireClass
import si.goat.mobile.core.transport.PenChannel

/**
 * Cohesive UniFFI adapter for `PenPairingService` (identity, pairing, cloud device login, account
 * phone admit, push registration) and `ComposerOutboxHandle` backing [UniFFINativeClientBridge].
 */
internal class UniFFIPairingAndOutboxAdapter(
    private val topLevelClass: Class<*>,
    private val penPairingService: Any?,
    private val composerOutboxProvider: () -> Any,
) {
    private val pkg: String = UniFFINativeClientBridge.PKG

    private fun requirePairingService(): Any = penPairingService ?: error("PenPairingService unavailable")

    private fun buildFfiDial(dial: PenPairingDialRequest): Any = constructRecord(
        requireClass("$pkg.PenServiceDial"),
        dial.nodeId,
        dial.remoteNoisePubB64,
        dial.localNoiseKeyB64,
        dial.relays,
        dial.direct,
        dial.service,
        dial.timeoutMs,
    )

    // ---- PenPairingService ----

    fun compiledRelays(): List<String> {
        val svc = penPairingService ?: return PenChannel.DEFAULT_RELEASE_RELAYS
        return (invokeInstance(svc, "compiledRelays") as? List<*>)
            ?.filterIsInstance<String>()
            ?.takeIf { it.isNotEmpty() }
            ?: PenChannel.DEFAULT_RELEASE_RELAYS
    }

    fun newPenIdentity(): PenPhoneIdentityRecord {
        val raw = invokeStatic(topLevelClass, "penPairingNewIdentity")
            ?: error("penPairingNewIdentity returned null")
        return PenPhoneIdentityRecord(
            nodeId = readString(raw, "nodeId"),
            noisePubB64 = readString(raw, "noisePubB64"),
            signPubB64 = readString(raw, "signPubB64"),
            noiseKeyB64 = readNullableString(raw, "noiseKeyB64").orEmpty(),
        )
    }

    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord {
        val raw = invokeStatic(topLevelClass, "penPairingIdentityFromNoiseKey", noiseKeyB64)
            ?: error("penPairingIdentityFromNoiseKey returned null")
        return PenPhoneIdentityRecord(
            nodeId = readString(raw, "nodeId"),
            noisePubB64 = readString(raw, "noisePubB64"),
            signPubB64 = readString(raw, "signPubB64"),
            noiseKeyB64 = noiseKeyB64,
        )
    }

    fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord {
        val opened = invokeInstance(requirePairingService(), "pairOpen", buildFfiDial(dial), inviteSecretB64)
            ?: error("PenPairingService.pairOpen returned null")
        return PenPairingOpenedRecord(
            pairingId = readString(opened, "pairingId"),
            code = readString(opened, "code"),
            sasB64 = readString(opened, "sasB64"),
            handshakeHashB64 = readString(opened, "handshakeHashB64"),
        )
    }

    fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long): PenPairingHttpResponse {
        val resp = invokeInstance(requirePairingService(), "pairRequest", pairingId, method, path, body, timeoutMs)
            ?: error("PenPairingService.pairRequest returned null")
        return PenPairingHttpResponse(readInt(resp, "status"), readString(resp, "body"))
    }

    fun pairClose(pairingId: String) {
        penPairingService?.let { svc -> runCatching { invokeInstance(svc, "pairClose", pairingId) } }
    }

    fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String, timeoutMs: Long): String =
        invokeInstance(requirePairingService(), "startDeviceLogin", noiseKeyB64, loginUrl, provider, deviceName, timeoutMs.toULong()) as? String
            ?: error("PenPairingService.startDeviceLogin returned null")

    fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String, timeoutMs: Long): String =
        invokeInstance(requirePairingService(), "pollDeviceToken", noiseKeyB64, loginUrl, deviceCode, timeoutMs.toULong()) as? String
            ?: error("PenPairingService.pollDeviceToken returned null")

    fun requestAccountPhoneAdmit(dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String): String =
        invokeInstance(requirePairingService(), "requestAccountPhoneAdmit", buildFfiDial(dial), assertionJson, deviceName, platform) as? String
            ?: error("PenPairingService.requestAccountPhoneAdmit returned null")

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
    ): Boolean {
        val raw = invokeInstance(
            requirePairingService(),
            "registerPushDevice",
            noiseKeyB64,
            baseUrl,
            accountId,
            deviceId,
            platform,
            pushToken,
            environment,
            entitlement,
            timeoutMs.toULong(),
        ) ?: error("PenPairingService.registerPushDevice returned null")
        return readBoolean(raw, "registered", true)
    }

    fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long,
    ) {
        invokeInstance(
            requirePairingService(),
            "unregisterPushDevice",
            noiseKeyB64,
            baseUrl,
            accountId,
            deviceId,
            entitlement,
            timeoutMs.toULong(),
        )
    }

    // ---- ComposerOutboxHandle ----

    fun enqueueOutboxMessage(
        entryId: String,
        clientRequestId: String,
        environmentId: String,
        threadId: String,
        payloadJson: String,
        nowMs: Long,
        kind: NativeOutboxKind,
    ): Boolean {
        val kindName = when (kind) {
            NativeOutboxKind.THREAD_MESSAGE -> "THREAD_MESSAGE"
            NativeOutboxKind.OFFLINE_APPROVAL -> "OFFLINE_APPROVAL"
        }
        val ffiKind = enumConstant("$pkg.FfiOutboxEntryKind", kindName)
        val request = constructRecord(
            requireClass("$pkg.FfiOutboxEnqueueRequest"),
            entryId,
            clientRequestId,
            environmentId,
            threadId,
            ffiKind,
            payloadJson,
            emptyList<String>(),
            null,
        )
        invokeInstance(composerOutboxProvider(), "enqueueOutboxEntry", request, nowMs)
        return true
    }

    fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int): List<NativeOutboxEntryRecord> =
        (invokeInstance(composerOutboxProvider(), "takeReadyForDispatch", environmentId, socketGeneration, nowMs, maxEntries) as? List<*>)
            ?.filterNotNull()?.map(::parseOutboxEntry) ?: emptyList()

    fun onOutboxSocketReconnected(environmentId: String, newSocketGeneration: Long, nowMs: Long): List<NativeOutboxEntryRecord> =
        (invokeInstance(composerOutboxProvider(), "onSocketReconnected", environmentId, newSocketGeneration, nowMs) as? List<*>)
            ?.filterNotNull()?.map(::parseOutboxEntry) ?: emptyList()

    fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) {
        runCatching { invokeInstance(composerOutboxProvider(), "ackDelivered", clientRequestId, nowMs) }
    }

    fun recordOutboxFailure(clientRequestId: String, socketGeneration: Long, error: String, permanent: Boolean, nowMs: Long) {
        val method = if (permanent) "recordPermanentFailure" else "recordTransientFailure"
        runCatching { invokeInstance(composerOutboxProvider(), method, clientRequestId, socketGeneration, error, nowMs) }
    }

    fun retryOutboxEntry(entryId: String, nowMs: Long): Boolean =
        runCatching { invokeInstance(composerOutboxProvider(), "retryFailedOutboxEntry", entryId, nowMs) != null }.getOrDefault(false)

    fun cancelOutboxEntry(entryId: String, nowMs: Long): Boolean =
        runCatching { invokeInstance(composerOutboxProvider(), "cancelOutboxEntry", entryId, nowMs) != null }.getOrDefault(false)

    fun listOutboxEntries(environmentId: String?): List<NativeOutboxEntryRecord> =
        runCatching {
            (invokeInstance(composerOutboxProvider(), "listOutboxEntries", environmentId, null) as? List<*>)
                ?.filterNotNull()?.map(::parseOutboxEntry) ?: emptyList()
        }.getOrDefault(emptyList())
}
