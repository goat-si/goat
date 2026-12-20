package si.goat.mobile.features.voiceinput

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.cutover.SecureSecretStore
import si.goat.mobile.features.voiceinput.live.LiveVoiceByokProvider
import si.goat.mobile.features.voiceinput.live.LiveVoiceByokSecret
import si.goat.mobile.features.voiceinput.live.LiveVoiceByokValidationError
import si.goat.mobile.features.voiceinput.live.LiveVoiceHearingProvider
import si.goat.mobile.features.voiceinput.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voiceinput.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voiceinput.live.LiveVoiceSpeakingProvider
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voiceinput.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voiceinput.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voiceinput.live.LiveVoiceWsFrame

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveVoiceV2ByokStoreTest {

    private class InMemorySecureSecretStore : SecureSecretStore {
        val entries = linkedMapOf<String, String>()

        override fun getString(key: String): String? = entries[key]

        override fun putString(key: String, value: String): Boolean {
            entries[key] = value
            return true
        }

        override fun remove(key: String): Boolean {
            entries.remove(key)
            return true
        }

        override fun contains(key: String): Boolean = entries.containsKey(key)
    }

    @Test
    fun supportsAllFourByokProvidersWithExactWireSlugs() {
        assertEquals(
            listOf("elevenlabs", "openai", "gemini", "xai"),
            LiveVoiceByokProvider.entries.map { it.wireSlug },
        )
        assertEquals(LiveVoiceByokProvider.GROK, LiveVoiceByokProvider.fromWireSlug("xai"))
        assertEquals(LiveVoiceByokProvider.GROK, LiveVoiceByokProvider.fromWireSlug("grok"))
        assertEquals(LiveVoiceByokProvider.ELEVENLABS, LiveVoiceByokProvider.fromWireSlug("elevenlabs"))
        assertEquals(LiveVoiceByokProvider.OPENAI, LiveVoiceByokProvider.fromWireSlug("openai"))
        assertEquals(LiveVoiceByokProvider.GEMINI, LiveVoiceByokProvider.fromWireSlug("gemini"))
    }

    @Test
    fun secretWrapperNeverLeaksPlaintextInToStringOrMaskedHintAndZeroizesOnClear() {
        val raw = "sk-live-super-secret-value-9876"
        val secret = LiveVoiceByokSecret.parse(raw).getOrThrow()

        assertFalse(secret.toString().contains(raw))
        assertFalse(secret.toString().contains("9876"))
        assertFalse(secret.maskedHint().contains("super-secret"))
        assertTrue(secret.maskedHint().endsWith("9876"))
        assertEquals(raw, secret.useRaw { it })

        secret.clear()
        assertTrue(secret.isCleared())
        assertEquals("", secret.useRaw { it })
    }

    @Test
    fun secretParserRejectsConsumerOAuthJwtBearerAndCookieTokensFailClosed() {
        val oauthSamples = listOf(
            "Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjMifQ.sig",
            "eyJhbGciOiJSUzI1NiJ9.eyJlbWFpbCI6InVzZXJAZXhhbXBsZS5jb20ifQ.signature123",
            "eyJhbGciOiJkaXIifQ..iv.ciphertext.tag",
            "Cookie: session=abc123",
            "__Secure-next-auth.session-token=abcdef1234567890",
            "sess-consumer-openai-token-1234567890",
            "1//0gGoogleOAuthRefreshToken1234567890",
            "rt_refresh_token_1234567890abcdef",
            "at_access_token_1234567890abcdef",
            "oauthToken1234567890abcdef",
            "ya29.a0AfH6SMC_google_oauth_token",
        )
        oauthSamples.forEach { bad ->
            val res = LiveVoiceByokSecret.parse(bad)
            assertTrue("Expected failure for $bad", res.isFailure)
            assertTrue(
                "Expected ConsumerOAuthRejected for $bad, got ${res.exceptionOrNull()}",
                res.exceptionOrNull() is LiveVoiceByokValidationError.ConsumerOAuthRejected,
            )
        }

        // AQ. is allowed for Gemini AI Studio keys, rejected for non-Gemini providers
        assertTrue(LiveVoiceByokSecret.parse("AQ.Ab8RN6ValidGeminiKey1234567890", LiveVoiceByokProvider.GEMINI).isSuccess)
        val aqForOpenAi = LiveVoiceByokSecret.parse("AQ.Ab8RN6GoogleSession1234567890", LiveVoiceByokProvider.OPENAI)
        assertTrue(aqForOpenAi.exceptionOrNull() is LiveVoiceByokValidationError.ConsumerOAuthRejected)

        // Delimiters / short keys / control chars fail closed
        assertTrue(LiveVoiceByokSecret.parse("sk-valid\nheader-inject").exceptionOrNull() is LiveVoiceByokValidationError.InvalidFormat)
        assertTrue(LiveVoiceByokSecret.parse("sid=xyz;csrf=1234567890").exceptionOrNull() is LiveVoiceByokValidationError.InvalidFormat)
        assertTrue(LiveVoiceByokSecret.parse("sk-too-short").exceptionOrNull() is LiveVoiceByokValidationError.InvalidFormat)
    }

    @Test
    fun keystoreBoundaryPersistsSecretsOnlyInSecureStoreAndNeverLeaksIntoUiStateOrToString() {
        val secureStore = InMemorySecureSecretStore()
        val store = LiveVoiceV2ByokStore(secureStore)
        val secretKey = "el_prod_topsecret_key_4321"

        store.selectProvider(LiveVoiceByokProvider.ELEVENLABS)
        store.setHearingProvider(LiveVoiceHearingProvider.ELEVENLABS)
        store.setSpeakingProvider(LiveVoiceSpeakingProvider.ELEVENLABS)

        val saved = store.saveLocalKey(LiveVoiceByokProvider.ELEVENLABS, secretKey)
        assertTrue(saved.isSuccess)
        assertTrue(store.hasLocalKey(LiveVoiceByokProvider.ELEVENLABS))
        assertEquals(LiveVoiceByokProvider.ELEVENLABS, store.state.value.selectedProvider)
        assertTrue(LiveVoiceByokProvider.ELEVENLABS in store.state.value.configuredLocalProviders)
        assertFalse(store.state.value.consumerOauthProxyingAllowed)

        // UI state and store toString must NEVER contain plaintext key
        assertFalse(store.state.value.toString().contains(secretKey))
        assertFalse(store.toString().contains(secretKey))

        // Reloading from the same SecureSecretStore preserves preferences + key presence
        val reloaded = LiveVoiceV2ByokStore(secureStore)
        assertEquals(LiveVoiceByokProvider.ELEVENLABS, reloaded.state.value.selectedProvider)
        assertEquals(LiveVoiceHearingProvider.ELEVENLABS, reloaded.state.value.hearingProvider)
        assertEquals(LiveVoiceSpeakingProvider.ELEVENLABS, reloaded.state.value.speakingProvider)
        assertTrue(reloaded.hasLocalKey(LiveVoiceByokProvider.ELEVENLABS))

        val readSecret = reloaded.readLocalKeyForUse(LiveVoiceByokProvider.ELEVENLABS)
        assertNotNull(readSecret)
        assertEquals(secretKey, readSecret!!.useRaw { it })
        readSecret.clear()

        assertTrue(reloaded.removeLocalKey(LiveVoiceByokProvider.ELEVENLABS))
        assertFalse(reloaded.hasLocalKey(LiveVoiceByokProvider.ELEVENLABS))
        assertNull(reloaded.readLocalKeyForUse(LiveVoiceByokProvider.ELEVENLABS))
    }

    @Test
    fun syncKeyToHostVaultUploadsWriteOnlyAndLeavesPhoneKeyFreeByDefault() = runTest {
        val secureStore = InMemorySecureSecretStore()
        val store = LiveVoiceV2ByokStore(secureStore)
        val rawKey = "AIzaSyTestGeminiKey00009999"
        val receivedPaths = mutableListOf<String>()

        val wireClient = LiveVoiceV2WireClient(
            http = object : LiveVoiceHttpTransport {
                override suspend fun request(
                    method: String,
                    path: String,
                    contentType: String?,
                    body: ByteArray?,
                ): LiveVoiceHttpResponse {
                    receivedPaths += "$method $path"
                    return LiveVoiceHttpResponse(
                        status = 200,
                        body = """
                            {
                              "consumerOauthProxyingAllowed": false,
                              "providers": [
                                {
                                  "provider": "gemini",
                                  "label": "Gemini",
                                  "hasStoredKey": true,
                                  "keySource": "vault",
                                  "ready": true,
                                  "supportsRealtime": true,
                                  "supportsStt": true,
                                  "supportsTts": true,
                                  "defaultVoice": "Puck",
                                  "voices": []
                                }
                              ],
                              "settings": {"hearingProvider":"gemini","speakingProvider":"gemini"}
                            }
                        """.trimIndent().toByteArray(),
                    )
                }
            },
            webSocket = object : LiveVoiceWebSocketTransport {
                override suspend fun connect(path: String): LiveVoiceWebSocketConnection =
                    object : LiveVoiceWebSocketConnection {
                        override val incomingFrames: Flow<LiveVoiceWsFrame> = emptyFlow()
                        override suspend fun sendText(payload: String): Boolean = true
                        override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean = true
                        override suspend fun close(code: Int, reason: String) = Unit
                    }
            },
        )

        val result = store.syncKeyToHostVault(
            wireClient = wireClient,
            provider = LiveVoiceByokProvider.GEMINI,
            rawKey = rawKey,
            retainLocalKeystoreCopy = false,
        )

        assertTrue(result.isSuccess)
        assertEquals(listOf("PUT /api/speech/live/providers/gemini/key"), receivedPaths)
        assertFalse(store.hasLocalKey(LiveVoiceByokProvider.GEMINI))
        assertTrue(store.state.value.hostSnapshot?.providers?.single()?.hasStoredKey == true)
        assertFalse(store.state.value.toString().contains(rawKey))
    }
}
