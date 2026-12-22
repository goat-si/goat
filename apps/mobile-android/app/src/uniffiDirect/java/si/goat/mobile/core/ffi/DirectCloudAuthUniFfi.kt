package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.CloudAuthManagerHandle
import expo.modules.goatpenrs.core.DpopSignerBridge
import expo.modules.goatpenrs.core.FfiCloudAuthConfig as NativeCloudAuthConfig
import expo.modules.goatpenrs.core.FfiCloudAuthException as NativeCloudAuthException
import expo.modules.goatpenrs.core.FfiCloudSessionMeta as NativeCloudSessionMeta
import expo.modules.goatpenrs.core.FfiCloudSessionState as NativeCloudSessionState
import expo.modules.goatpenrs.core.FfiCloudTokensInput as NativeCloudTokensInput
import expo.modules.goatpenrs.core.FfiDpopPublicJwk as NativeDpopPublicJwk
import expo.modules.goatpenrs.core.FfiDpopSignerException as NativeDpopSignerException
import expo.modules.goatpenrs.core.FfiRefreshStartOutcome as NativeRefreshStartOutcome
import expo.modules.goatpenrs.core.FfiRefreshTicket as NativeRefreshTicket
import expo.modules.goatpenrs.core.FfiSecretStoreException as NativeSecretStoreException
import expo.modules.goatpenrs.core.PenAccountRoomEvents
import expo.modules.goatpenrs.core.PenChannel as NativePenChannel
import expo.modules.goatpenrs.core.PenPairingService
import expo.modules.goatpenrs.core.PenServiceDial
import expo.modules.goatpenrs.core.PenServiceException
import expo.modules.goatpenrs.core.SecretStoreBridge
import expo.modules.goatpenrs.core.defaultCloudAuthConfig as nativeDefaultCloudAuthConfig
import expo.modules.goatpenrs.core.defaultPenPairingConfig
import expo.modules.goatpenrs.core.parsePairingLinkJson as nativeParsePairingLinkJson
import expo.modules.goatpenrs.core.penPairingIdentityFromNoiseKey
import expo.modules.goatpenrs.core.penPairingNewIdentity
import si.goat.mobile.core.auth.FfiCloudAuthConfig
import si.goat.mobile.core.auth.FfiCloudAuthException
import si.goat.mobile.core.auth.FfiCloudSessionMeta
import si.goat.mobile.core.auth.FfiCloudSessionState
import si.goat.mobile.core.auth.FfiCloudTokensInput
import si.goat.mobile.core.auth.FfiDpopProofResult
import si.goat.mobile.core.auth.FfiDpopSignerError
import si.goat.mobile.core.auth.FfiOAuthCallbackResult
import si.goat.mobile.core.auth.FfiRefreshStartOutcome
import si.goat.mobile.core.auth.FfiRefreshTicket
import si.goat.mobile.core.auth.FfiSecretStoreError
import si.goat.mobile.core.auth.RustCloudAuthManagerBinding
import si.goat.mobile.core.auth.RustDpopSignerBridge
import si.goat.mobile.core.auth.RustSecretStoreBridge
import si.goat.mobile.core.transport.PenBridgeException
import si.goat.mobile.core.transport.PenChannel

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for `CloudAuthManagerHandle`,
 * `DpopSignerBridge`, `SecretStoreBridge`, `PenPairingService`, and `parse_pairing_link_json`.
 * Catches ONLY [LinkageError] for JVM hosts without native `.so`; Rust auth errors propagate, and Pen service errors
 * propagate as [PenBridgeException] with their code (G3-02).
 */
internal object DirectCloudAuthUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun defaultCloudAuthConfig(): FfiCloudAuthConfig? =
        try {
            val raw = nativeDefaultCloudAuthConfig()
            FfiCloudAuthConfig(
                vaultNamespace = raw.vaultNamespace,
                allowLoopbackHttp = raw.allowLoopbackHttp,
                refreshSkewMs = raw.refreshSkewMs.toLong(),
                maxDpopNonceOrigins = raw.maxDpopNonceOrigins.toInt(),
                stateDirPath = raw.stateDirPath,
            )
        } catch (_: LinkageError) {
            null
        }

    fun openCloudAuthManager(
        secretStore: RustSecretStoreBridge,
        dpopSigner: RustDpopSignerBridge,
        config: FfiCloudAuthConfig = FfiCloudAuthConfig(),
    ): RustCloudAuthManagerBinding? =
        try {
            val ffiConfig = NativeCloudAuthConfig(
                vaultNamespace = config.vaultNamespace,
                allowLoopbackHttp = config.allowLoopbackHttp,
                refreshSkewMs = config.refreshSkewMs.coerceAtLeast(0L).toULong(),
                maxDpopNonceOrigins = config.maxDpopNonceOrigins.coerceAtLeast(0).toUInt(),
                stateDirPath = config.stateDirPath,
            )
            val handle = CloudAuthManagerHandle(
                secretStore = DirectSecretStoreBridgeAdapter(secretStore),
                dpopSigner = DirectDpopSignerBridgeAdapter(dpopSigner),
                config = ffiConfig,
            )
            DirectCloudAuthManagerBinding(handle)
        } catch (_: LinkageError) {
            null
        } catch (err: NativeCloudAuthException) {
            throw err.toDomain()
        }

    fun parsePairingLinkJson(rawInput: String, optionsJson: String? = null): String? =
        try {
            nativeParsePairingLinkJson(rawInput, optionsJson)
        } catch (_: LinkageError) {
            null
        } catch (failed: PenServiceException) {
            throw failed.toDomain()
        }

    fun newPenIdentity(): PenPhoneIdentityRecord? =
        try {
            val raw = penPairingNewIdentity()
            PenPhoneIdentityRecord(
                nodeId = raw.nodeId,
                noisePubB64 = raw.noisePubB64,
                signPubB64 = raw.signPubB64,
                noiseKeyB64 = raw.noiseKeyB64.orEmpty(),
            )
        } catch (_: LinkageError) {
            null
        } catch (failed: PenServiceException) {
            throw failed.toDomain()
        }

    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord? =
        try {
            val raw = penPairingIdentityFromNoiseKey(noiseKeyB64)
            PenPhoneIdentityRecord(
                nodeId = raw.nodeId,
                noisePubB64 = raw.noisePubB64,
                signPubB64 = raw.signPubB64,
                noiseKeyB64 = noiseKeyB64,
            )
        } catch (_: LinkageError) {
            null
        } catch (failed: PenServiceException) {
            throw failed.toDomain()
        }

    fun createPenPairingService(penChannel: PenChannel): RustPenPairingServiceHandle? =
        try {
            val ffiChannel = if (penChannel == PenChannel.DEV) NativePenChannel.DEV else NativePenChannel.RELEASE
            val cfg = defaultPenPairingConfig().copy(channel = ffiChannel)
            DirectPenPairingServiceHandle(PenPairingService(cfg))
        } catch (_: LinkageError) {
            null
        } catch (failed: PenServiceException) {
            throw failed.toDomain()
        }
}

private class DirectSecretStoreBridgeAdapter(
    private val delegate: RustSecretStoreBridge,
) : SecretStoreBridge {
    override fun getSecret(key: String): String? =
        try {
            delegate.getSecret(key)
        } catch (err: FfiSecretStoreError) {
            throw err.toNative()
        } catch (_: Throwable) {
            throw NativeSecretStoreException.Unexpected("secret store callback failed")
        }

    override fun setSecret(key: String, value: String) {
        try {
            delegate.setSecret(key, value)
        } catch (err: FfiSecretStoreError) {
            throw err.toNative()
        } catch (_: Throwable) {
            throw NativeSecretStoreException.Unexpected("secret store callback failed")
        }
    }

    override fun deleteSecret(key: String) {
        try {
            delegate.deleteSecret(key)
        } catch (err: FfiSecretStoreError) {
            throw err.toNative()
        } catch (_: Throwable) {
            throw NativeSecretStoreException.Unexpected("secret store callback failed")
        }
    }

    private fun FfiSecretStoreError.toNative(): NativeSecretStoreException = when (this) {
        is FfiSecretStoreError.Locked -> NativeSecretStoreException.Locked("platform secret store is locked")
        is FfiSecretStoreError.Unavailable -> NativeSecretStoreException.Unavailable("platform secret store is unavailable")
        is FfiSecretStoreError.InvalidKey -> NativeSecretStoreException.InvalidKey("platform secret store rejected key")
        is FfiSecretStoreError.Storage -> NativeSecretStoreException.Storage("platform secret store operation failed")
    }
}

private class DirectDpopSignerBridgeAdapter(
    private val delegate: RustDpopSignerBridge,
) : DpopSignerBridge {
    override fun publicKeyJwk(): NativeDpopPublicJwk =
        try {
            val jwk = delegate.publicKeyJwk()
            NativeDpopPublicJwk(kty = jwk.kty, crv = jwk.crv, x = jwk.x, y = jwk.y)
        } catch (err: FfiDpopSignerError) {
            throw err.toNative()
        } catch (_: Throwable) {
            throw NativeDpopSignerException.Unexpected("DPoP signer callback failed")
        }

    override fun signEs256(signingInput: ByteArray): ByteArray =
        try {
            delegate.signEs256(signingInput)
        } catch (err: FfiDpopSignerError) {
            throw err.toNative()
        } catch (_: Throwable) {
            throw NativeDpopSignerException.Unexpected("DPoP signer callback failed")
        }

    private fun FfiDpopSignerError.toNative(): NativeDpopSignerException = when (this) {
        is FfiDpopSignerError.Locked -> NativeDpopSignerException.Locked("platform DPoP signer is locked")
        is FfiDpopSignerError.Unavailable -> NativeDpopSignerException.Unavailable("platform DPoP signer is unavailable")
        is FfiDpopSignerError.InvalidPublicKey -> NativeDpopSignerException.InvalidPublicKey("platform DPoP public key is invalid")
        is FfiDpopSignerError.SigningFailed -> NativeDpopSignerException.SigningFailed("platform DPoP ES256 signing failed")
        is FfiDpopSignerError.Unexpected -> NativeDpopSignerException.Unexpected("unexpected DPoP signer callback failure")
    }
}

private class DirectCloudAuthManagerBinding(
    private val handle: CloudAuthManagerHandle,
) : RustCloudAuthManagerBinding, AutoCloseable {
    private inline fun <T> mapCall(block: () -> T): T =
        try {
            block()
        } catch (err: NativeCloudAuthException) {
            throw err.toDomain()
        }

    override fun restoreSession(nowMs: Long): FfiCloudSessionMeta? = mapCall {
        handle.restoreSession(nowMs.coerceAtLeast(0L).toULong())?.toDomain()
    }

    override fun signIn(tokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta = mapCall {
        tokens.toNative().use { nativeTokens ->
            handle.signIn(nativeTokens, nowMs.coerceAtLeast(0L).toULong()).toDomain()
        }
    }

    override fun sessionMeta(nowMs: Long): FfiCloudSessionMeta? = mapCall {
        handle.sessionMeta(nowMs.coerceAtLeast(0L).toULong())?.toDomain()
    }

    override fun sessionState(nowMs: Long): FfiCloudSessionState = mapCall {
        handle.sessionState(nowMs.coerceAtLeast(0L).toULong()).toDomain()
    }

    override fun verifyOAuthCallback(
        callbackUrl: String,
        expectedRedirectUri: String,
        expectedState: String,
    ): FfiOAuthCallbackResult = mapCall {
        handle.verifyOauthCallback(callbackUrl, expectedRedirectUri, expectedState).use { raw ->
            FfiOAuthCallbackResult(code = raw.code(), state = raw.state())
        }
    }

    override fun beginRefresh(nowMs: Long, force: Boolean): FfiRefreshStartOutcome = mapCall {
        when (val out = handle.beginRefresh(nowMs.coerceAtLeast(0L).toULong(), force)) {
            is NativeRefreshStartOutcome.FreshTokenAvailable ->
                FfiRefreshStartOutcome.FreshTokenAvailable(out.expiresAtMs.toLong())
            is NativeRefreshStartOutcome.Proceed ->
                FfiRefreshStartOutcome.Proceed(out.sessionGeneration.toLong(), out.refreshEpoch.toLong())
            is NativeRefreshStartOutcome.InFlight ->
                FfiRefreshStartOutcome.InFlight(out.refreshEpoch.toLong())
        }
    }

    override fun commitRefresh(
        ticket: FfiRefreshTicket,
        newTokens: FfiCloudTokensInput,
        nowMs: Long,
    ): FfiCloudSessionMeta = mapCall {
        val nativeTicket = NativeRefreshTicket(
            sessionGeneration = ticket.sessionGeneration.coerceAtLeast(0L).toULong(),
            refreshEpoch = ticket.refreshEpoch.coerceAtLeast(0L).toULong(),
        )
        newTokens.toNative().use { nativeTokens ->
            handle.commitRefresh(nativeTicket, nativeTokens, nowMs.coerceAtLeast(0L).toULong()).toDomain()
        }
    }

    override fun abortRefresh(ticket: FfiRefreshTicket): Boolean = mapCall {
        val nativeTicket = NativeRefreshTicket(
            sessionGeneration = ticket.sessionGeneration.coerceAtLeast(0L).toULong(),
            refreshEpoch = ticket.refreshEpoch.coerceAtLeast(0L).toULong(),
        )
        handle.abortRefresh(nativeTicket)
    }

    override fun recordDpopNonce(targetUrl: String, nonce: String): String = mapCall {
        handle.recordDpopNonce(targetUrl, nonce)
    }

    override fun mintDpopProof(
        httpMethod: String,
        targetUrl: String,
        nonce: String?,
        issuedAtSecs: Long,
        bindAccessToken: Boolean,
    ): FfiDpopProofResult = mapCall {
        handle.mintDpopProof(
            httpMethod = httpMethod,
            targetUrl = targetUrl,
            nonce = nonce,
            issuedAtSecs = issuedAtSecs.coerceAtLeast(0L).toULong(),
            bindAccessToken = bindAccessToken,
        ).use { raw ->
            FfiDpopProofResult(
                proofJwt = raw.proofJwt(),
                jwkThumbprint = raw.jwkThumbprint(),
                htm = raw.htm(),
                htu = raw.htu(),
                jti = raw.jti(),
                issuedAtSecs = raw.issuedAtSecs().toLong(),
                nonceUsed = raw.nonceUsed(),
            )
        }
    }

    override fun publicKeyThumbprint(): String = mapCall { handle.publicKeyThumbprint() }

    override fun signOut() = mapCall { handle.signOut() }

    override fun markRevoked() = mapCall { handle.markRevoked() }

    override fun close() {
        runCatching { handle.close() }
    }

    private fun FfiCloudTokensInput.toNative(): NativeCloudTokensInput = NativeCloudTokensInput(
        accountId = accountId,
        accessToken = accessToken,
        refreshToken = refreshToken,
        expiresAtMs = expiresAtMs.coerceAtLeast(0L).toULong(),
        dpopThumbprint = dpopThumbprint,
    )

    private fun NativeCloudSessionState.toDomain(): FfiCloudSessionState = when (this) {
        NativeCloudSessionState.SIGNED_OUT -> FfiCloudSessionState.SIGNED_OUT
        NativeCloudSessionState.AUTHENTICATED -> FfiCloudSessionState.AUTHENTICATED
        NativeCloudSessionState.REFRESH_REQUIRED -> FfiCloudSessionState.REFRESH_REQUIRED
        NativeCloudSessionState.REVOKED -> FfiCloudSessionState.REVOKED
    }

    private fun NativeCloudSessionMeta.toDomain(): FfiCloudSessionMeta = FfiCloudSessionMeta(
        accountId = accountId,
        state = state.toDomain(),
        expiresAtMs = expiresAtMs?.toLong(),
    )
}

private fun NativeCloudAuthException.toDomain(): FfiCloudAuthException = when (this) {
    is NativeCloudAuthException.SignedOut -> FfiCloudAuthException.SignedOut()
    is NativeCloudAuthException.InvalidCallback -> FfiCloudAuthException.InvalidCallback(reason)
    is NativeCloudAuthException.DpopFailed -> FfiCloudAuthException.DpopFailed(reason)
    is NativeCloudAuthException.OriginRejected -> FfiCloudAuthException.OriginRejected(reason)
    is NativeCloudAuthException.InvalidInput -> FfiCloudAuthException.InvalidInput(reason)
    is NativeCloudAuthException.Conflict -> FfiCloudAuthException.Conflict(reason)
    is NativeCloudAuthException.SecretStoreLocked -> FfiCloudAuthException.SecretStoreFailed(reason)
    is NativeCloudAuthException.SecretStoreFailed -> FfiCloudAuthException.SecretStoreFailed(reason)
    is NativeCloudAuthException.DpopSignerLocked -> FfiCloudAuthException.DpopSignerFailed(reason)
    is NativeCloudAuthException.DpopSignerFailed -> FfiCloudAuthException.DpopSignerFailed(reason)
    is NativeCloudAuthException.TokenRefreshFailed -> FfiCloudAuthException.Conflict(reason)
    is NativeCloudAuthException.Internal -> FfiCloudAuthException.Conflict(reason)
    is NativeCloudAuthException.Poisoned -> FfiCloudAuthException.Conflict("cloud auth manager poisoned")
}

private fun PenServiceException.toDomain(): PenBridgeException = when (this) {
    is PenServiceException.Failed -> PenBridgeException(code, detail)
}

private inline fun <T> penCall(block: () -> T): T =
    try {
        block()
    } catch (failed: PenServiceException) {
        throw failed.toDomain()
    }

private class DirectPenPairingServiceHandle(
    private val service: PenPairingService,
) : RustPenPairingServiceHandle {
    private fun PenPairingDialRequest.toNative(): PenServiceDial = PenServiceDial(
        nodeId = nodeId,
        remoteNoisePubB64 = remoteNoisePubB64,
        localNoiseKeyB64 = localNoiseKeyB64,
        relays = relays,
        direct = direct,
        service = service,
        timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
    )

    override fun compiledRelays(): List<String> = penCall { service.compiledRelays() }

    override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord {
        val opened = penCall { service.pairOpen(dial.toNative(), inviteSecretB64) }
        return PenPairingOpenedRecord(opened.pairingId, opened.code, opened.sasB64, opened.handshakeHashB64)
    }

    override fun pairRequest(
        pairingId: String,
        method: String,
        path: String,
        body: String,
        timeoutMs: Long,
    ): PenPairingHttpResponse {
        val resp = penCall { service.pairRequest(pairingId, method, path, body, timeoutMs.coerceAtLeast(0L).toULong()) }
        return PenPairingHttpResponse(resp.status.toInt(), resp.body)
    }

    override fun pairClose(pairingId: String) = penCall { service.pairClose(pairingId) }

    override fun pairProbe(dial: PenPairingDialRequest, wsPath: String): Boolean =
        penCall { service.pairProbe(dial.toNative(), wsPath) }

    override fun pairReadFirstFrame(dial: PenPairingDialRequest, wsPath: String, timeoutMs: Long): String =
        penCall { service.pairReadFirstFrame(dial.toNative(), wsPath, timeoutMs.coerceAtLeast(0L).toULong()) }

    override fun startDeviceLogin(
        noiseKeyB64: String,
        loginUrl: String,
        provider: String,
        deviceName: String,
        timeoutMs: Long,
    ): String = penCall { service.startDeviceLogin(noiseKeyB64, loginUrl, provider, deviceName, timeoutMs.coerceAtLeast(0L).toULong()) }

    override fun pollDeviceToken(
        noiseKeyB64: String,
        loginUrl: String,
        deviceCode: String,
        timeoutMs: Long,
    ): String = penCall { service.pollDeviceToken(noiseKeyB64, loginUrl, deviceCode, timeoutMs.coerceAtLeast(0L).toULong()) }

    override fun requestAccountPhoneAdmit(
        dial: PenPairingDialRequest,
        assertionJson: String,
        deviceName: String,
        platform: String,
    ): String = penCall { service.requestAccountPhoneAdmit(dial.toNative(), assertionJson, deviceName, platform) }

    override fun fetchAccountRoomKey(dial: PenPairingDialRequest): String =
        penCall { service.fetchAccountRoomKey(dial.toNative()) }

    override fun subscribeAccountRoom(
        noiseKeyB64: String,
        accountId: String,
        roomKeyB64: String,
        relayUrl: String,
        entitlement: String,
        events: RustPenAccountRoomEvents,
    ): String = service.subscribeAccountRoom(
        noiseKeyB64 = noiseKeyB64,
        accountId = accountId,
        roomKeyB64 = roomKeyB64,
        relayUrl = relayUrl,
        entitlement = entitlement,
        events = object : PenAccountRoomEvents {
            override fun onPresence(roomId: String, snapshotJson: String) = events.onPresence(roomId, snapshotJson)
            override fun onState(roomId: String, state: String) = events.onState(roomId, state)
            override fun onError(roomId: String, message: String) = events.onError(roomId, message)
        },
    )

    override fun updateAccountRoomNetworkState(roomId: String, state: String) =
        service.updateAccountRoomNetworkState(roomId, state)

    override fun stopAccountRoom(roomId: String) = service.stopAccountRoom(roomId)

    override fun registerPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        platform: String,
        pushToken: String,
        environment: String,
        entitlement: String,
        timeoutMs: Long,
    ): Boolean = service.registerPushDevice(
        noiseKeyB64 = noiseKeyB64,
        baseUrl = baseUrl,
        accountId = accountId,
        deviceId = deviceId,
        platform = platform,
        pushToken = pushToken,
        environment = environment,
        entitlement = entitlement,
        timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
    ).registered

    override fun unregisterPushDevice(
        noiseKeyB64: String,
        baseUrl: String,
        accountId: String,
        deviceId: String,
        entitlement: String,
        timeoutMs: Long,
    ) = service.unregisterPushDevice(
        noiseKeyB64 = noiseKeyB64,
        baseUrl = baseUrl,
        accountId = accountId,
        deviceId = deviceId,
        entitlement = entitlement,
        timeoutMs = timeoutMs.coerceAtLeast(0L).toULong(),
    )

    override fun shutdown() {
        runCatching { service.shutdown() }
        runCatching { service.close() }
    }
}
