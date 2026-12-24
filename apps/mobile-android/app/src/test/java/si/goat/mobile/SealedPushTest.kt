package si.goat.mobile

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.os.SystemClock
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.math.BigInteger
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.push.SealedPushEnvelope
import si.goat.mobile.core.push.SealedPushException
import si.goat.mobile.core.push.SealedPushKey
import si.goat.mobile.core.push.SealedPushKeys
import si.goat.mobile.core.push.SealedPushProvisioner
import si.goat.mobile.core.push.SealedPushReceiver
import si.goat.mobile.core.push.SealedPushReplayWindow
import si.goat.mobile.core.push.SealedPushStore
import si.goat.mobile.core.push.base64Url
import si.goat.mobile.core.push.toHex
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel

/** The phone's half of goat.push.seal.v1, held to the fixture the host, both relays and iOS use. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = android.app.Application::class)
class SealedPushTest {
    private class MemorySecrets : SecureSecretStore {
        val values = HashMap<String, String>()
        var writable = true
        override fun getString(key: String) = values[key]
        override fun putString(key: String, value: String) = writable.also { if (it) values[key] = value }
        override fun remove(key: String) = values.remove(key) != null
        override fun contains(key: String) = key in values
    }

    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val manager = context.getSystemService(NotificationManager::class.java)!!
    private val secrets = MemorySecrets()
    private val store = SealedPushStore(secrets)
    private val fixture = JSONObject(fixtureFile().readText())
    private val valid = fixture.getJSONArray("vectors").getJSONObject(0)

    private fun fixtureFile(): File {
        val path = "crates/goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json"
        return generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, path) }.first(File::isFile)
    }

    @Before fun setUp() {
        SealedPushReceiver.secretsForTests = secrets
        GoatPushMessageHandler.isAppInForeground = { false }
    }

    @After fun tearDown() {
        SealedPushReceiver.secretsForTests = null
        GoatPushMessageHandler.resetForegroundCheckForTests()
    }

    private fun JSONArray.objects() = (0 until length()).map(::getJSONObject)

    private fun bytes(hex: String) = hex.chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    private fun key(v: JSONObject, change: JSONObject = JSONObject(), environment: String = "env_1") = SealedPushKey(
        change.optString("accountId", v.getString("accountId")), change.optString("deviceId", v.getString("deviceId")),
        environment, "mac", v.getLong("keyEpoch"), bytes(v.getString("ikmHex")),
    )

    private fun envelope(v: JSONObject, change: JSONObject = JSONObject()): SealedPushEnvelope {
        val e = JSONObject(v.toString()).apply { change.keys().forEach { put(it, change.get(it)) } }
        return SealedPushEnvelope(1, e.getString("kid"), e.getLong("keyEpoch"), e.getLong("seq"), e.getString("op"), e.getString("collapseToken"), e.getString("ct"))
    }

    private fun data(e: SealedPushEnvelope) = mapOf(
        "goat_seal_v" to e.version.toString(), "goat_seal_kid" to e.kid, "goat_seal_ep" to e.epoch.toString(), "goat_seal_seq" to e.sequence.toString(),
        "goat_seal_op" to e.op, "goat_seal_c" to e.collapseToken, "goat_seal_ct" to e.ciphertext,
    )

    /** Seals as the host does, for payloads the fixture has none of. */
    private fun seal(key: SealedPushKey, sequence: Long, op: String, structuralKey: String, change: JSONObject.() -> Unit = {}): Map<String, String> {
        val payload = JSONObject().put("v", 1).put("op", op).put("eventId", "ev$sequence").put("kind", if (op == "clear") "dismiss" else "needs_you")
            .put("structuralKey", structuralKey).put("environmentId", "env_1").put("threadId", "thr_abc").put("tsMs", System.currentTimeMillis()).put("ttlSec", 3600)
        if (op == "alert") payload.put("title", "Deploy").put("body", "Ship build 42?").put("requestId", "req_42")
        payload.change()
        val bare = SealedPushEnvelope(1, key.kid, key.epoch, sequence, op, key.collapseToken(structuralKey), "")
        val (content, nonce) = key.derive(key.epoch, sequence)
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(content, "AES"), GCMParameterSpec(128, nonce))
        cipher.updateAAD(key.associatedData(bare))
        return data(bare.copy(ciphertext = base64Url(cipher.doFinal(payload.toString().toByteArray()))))
    }

    private fun shown() = manager.activeNotifications.map { it.notification.extras.getString(Notification.EXTRA_TEXT) }

    @Test fun vectorsDeriveAndOpen() {
        assertEquals(2, fixture.getJSONArray("vectors").length())
        for (v in fixture.getJSONArray("vectors").objects() + fixture.getJSONArray("boundaries").objects()) {
            val name = v.getString("name")
            val key = key(v)
            val e = envelope(v)
            val (content, nonce) = key.derive(e.epoch, e.sequence)
            assertEquals(name, v.getString("kid"), key.kid)
            assertEquals(name, v.getString("saltHex"), key.salt().toHex())
            assertEquals(name, v.getString("cekHex"), content.toHex())
            assertEquals(name, v.getString("nonceHex"), nonce.toHex())
            assertEquals(name, v.getString("aadHex"), key.associatedData(e).toHex())
            assertEquals(name, v.getString("collapseToken"), key.collapseToken(v.getString("structuralKey")))
            if (v.has("plaintext")) {
                assertEquals(name, v.getString("plaintext"), String(key.openBytes(e)))
                assertEquals(name, v.getString("structuralKey"), key.open(e).structuralKey)
            } else if (v.getInt("plaintextBytes") <= SealedPushKey.MAX_PLAINTEXT_BYTES) {
                assertEquals(name, v.getInt("plaintextBytes"), key.openBytes(e).size)
            } else {
                assertEquals(SealedPushException.Reason.ENVELOPE, assertThrows(name, SealedPushException::class.java) { key.openBytes(e) }.reason)
            }
        }
    }

    @Test fun aChangedEnvelopeDoesNotOpenAndLeavesTheLedgerAlone() {
        val tampered = fixture.getJSONArray("tampered").objects()
        assertEquals(9, tampered.size)
        for (t in tampered) {
            val change = t.getJSONObject("change")
            assertThrows(t.getString("name"), SealedPushException::class.java) { key(valid, change).open(envelope(valid, change)) }
        }
        assertThrows(SealedPushException::class.java) { key(valid, environment = "env_2").open(envelope(valid)) }

        assertTrue(store.add(key(valid)))
        val before = HashMap(secrets.values)
        val receiver = SealedPushReceiver(store) { 1_797_925_200_000 }
        val bad = tampered.first { it.getString("name") == "tampered_ciphertext" }.getJSONObject("change")
        assertTrue(receiver.open(data(envelope(valid, bad))) is SealedPushReceiver.Outcome.Unopened)
        assertEquals(before, secrets.values)
        assertTrue(receiver.open(data(envelope(valid))) is SealedPushReceiver.Outcome.Show)
        assertEquals("a replay", SealedPushReceiver.Outcome.NotNews, receiver.open(data(envelope(valid))))
    }

    @Test fun replayTraces() {
        for (trace in fixture.getJSONArray("replayTraces").objects()) {
            var window = SealedPushReplayWindow()
            for (step in trace.getJSONArray("steps").objects()) {
                val (next, verdict) = window.take(step.getLong("seq"))
                window = next
                assertEquals(trace.getString("name") + step, step.getString("verdict"), verdict.name.lowercase())
                assertEquals(step.getLong("highestSeq"), window.highest)
                assertEquals(BigInteger(step.getString("windowBitmapHex"), 16), window.bitmap)
            }
        }
    }

    @Test fun anAlertShowsOpensItsThreadAndIsClearedRemotely() {
        val key = key(valid)
        assertTrue(store.add(key))
        val request = "env:env_1/thr:thr_abc/req:req_42"
        val push = seal(key, 5, "alert", request)
        repeat(2) { GoatPushMessageHandler.onPushData(context, push) }
        val alert = manager.activeNotifications.single().notification
        assertEquals("GOAT", alert.extras.getString(Notification.EXTRA_TITLE))
        assertEquals("Needs your attention", alert.extras.getString(Notification.EXTRA_TEXT))
        assertEquals("thr_abc", shadowOf(alert.contentIntent).savedIntent.getStringExtra("threadId"))

        // One of another thread, and one the socket delivered for the same thread.
        GoatPushMessageHandler.onPushData(context, seal(key, 6, "alert", "env:env_1/thr:thr_other") { put("threadId", "thr_other"); remove("requestId") })
        val socket = """{"type":"phone_alert","eventId":"sock","threadId":"thr_abc","kind":"bot_reply","viaPush":false}"""
        PhoneAlertPoster(context, foreground = { false }).onFrame("env_1", socket, NotificationPrivacyMode.SAFE_GENERIC)
        assertEquals(3, manager.activeNotifications.size)

        GoatPushMessageHandler.onPushData(context, seal(key, 8, "clear", request))
        assertEquals("only that ask", 2, manager.activeNotifications.size)
        GoatPushMessageHandler.onPushData(context, seal(key, 9, "clear", "env:env_1/thr:thr_abc"))
        assertEquals("thr_other", manager.activeNotifications.single().notification.extras.getString("goat.thread"))
        // An alert sent before the clear and delivered after it.
        GoatPushMessageHandler.onPushData(context, seal(key, 7, "alert", request))
        assertEquals(1, manager.activeNotifications.size)
    }

    /** The payload has the computer's own id, "env_1"; this phone keeps it as "mac". */
    @Test fun aClearFindsAlertsUnderEitherNameOfTheComputer() {
        val key = key(valid)
        assertTrue(store.add(key))
        val thread = "env:env_1/thr:thr_abc"
        GoatPushMessageHandler.onPushData(context, seal(key, 5, "alert", "$thread/req:req_42"))
        val sealed = manager.activeNotifications.single().notification
        assertEquals("mac", sealed.extras.getString("goat.host"))
        assertEquals("mac", shadowOf(sealed.contentIntent).savedIntent.getStringExtra("environmentId"))
        for (host in listOf("mac", "env_1", "other")) {
            val socket = """{"type":"phone_alert","eventId":"sock-$host","threadId":"thr_abc","kind":"bot_reply","viaPush":false}"""
            PhoneAlertPoster(context, foreground = { false }).onFrame(host, socket, NotificationPrivacyMode.SAFE_GENERIC)
        }
        assertEquals(4, manager.activeNotifications.size)
        GoatPushMessageHandler.onPushData(context, seal(key, 6, "clear", thread) { put("tsMs", System.currentTimeMillis() + 1) })
        assertEquals("another computer's alert stays", "other", manager.activeNotifications.single().notification.extras.getString("goat.host"))
    }

    @Test fun aLateClearLeavesTheAlertsSentAfterIt() {
        val key = key(valid)
        assertTrue(store.add(key))
        val thread = "env:env_1/thr:thr_abc"
        val sentAt = System.currentTimeMillis() - 60_000
        // Robolectric's framework clock, which stamps notifications, starts near zero.
        assertTrue(SystemClock.setCurrentTimeMillis(System.currentTimeMillis()))
        GoatPushMessageHandler.onPushData(context, seal(key, 4, "alert", "$thread/req:old") { put("requestId", "old") })
        GoatPushMessageHandler.onPushData(context, seal(key, 6, "alert", "$thread/req:new") { put("requestId", "new") })
        // Over the socket after the clear was sent, and one that could not be opened.
        val socket = """{"type":"phone_alert","eventId":"sock","threadId":"thr_abc","kind":"bot_reply","viaPush":false}"""
        PhoneAlertPoster(context, foreground = { false }).onFrame("env_1", socket, NotificationPrivacyMode.SAFE_GENERIC)
        GoatPushMessageHandler.onPushData(context, seal(key, 7, "alert", thread) + ("goat_seal_ct" to "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"))
        assertEquals(4, manager.activeNotifications.size)
        GoatPushMessageHandler.onPushData(context, seal(key, 5, "clear", thread) { put("tsMs", sentAt) })
        assertEquals("only the older ask went", setOf("new", null), manager.activeNotifications.map { it.notification.extras.getString("goat.request") }.toSet())
        assertEquals(3, manager.activeNotifications.size)
        GoatPushMessageHandler.onPushData(context, seal(key, 8, "clear", thread) { put("tsMs", System.currentTimeMillis() + 1) })
        assertEquals(0, manager.activeNotifications.size)
    }

    @Test fun whatCannotBeOpenedStillRingsWithoutSayingAnything() {
        val key = key(valid)
        val push = seal(key, 1, "alert", "env:env_1/thr:thr_abc")
        GoatPushMessageHandler.onPushData(context, push)
        assertEquals("no key", listOf("New notification"), shown())
        val neutral = manager.activeNotifications.single().notification
        assertEquals("GOAT", neutral.extras.getString(Notification.EXTRA_TITLE))
        assertNull(shadowOf(neutral.contentIntent).savedIntent.data)
        assertNull(neutral.extras.getString("goat.thread"))
        manager.cancelAll()

        assertTrue(store.add(key))
        for ((name, bad) in listOf(
            "bad tag" to push + ("goat_seal_seq" to "2"),
            "malformed" to push - "goat_seal_kid",
            "too long" to push + ("goat_seal_ct" to "A".repeat(2753)),
        )) {
            GoatPushMessageHandler.onPushData(context, bad)
            assertEquals(name, listOf("New notification"), shown())
            manager.cancelAll()
        }
        GoatPushMessageHandler.onPushData(context, seal(key, 1000, "clear", "env:env_1/thr:thr_z"))
        GoatPushMessageHandler.onPushData(context, push)
        assertEquals("too far behind", listOf("New notification"), shown())
        // The clear of its slot removes it, though it was never opened.
        GoatPushMessageHandler.onPushData(context, seal(key, 1001, "clear", "env:env_1/thr:thr_abc"))
        assertEquals(emptyList<String>(), shown())

        // The ledger cannot be written: a replay could not be told, so the alert is not opened.
        secrets.writable = false
        GoatPushMessageHandler.onPushData(context, seal(key, 1002, "alert", "env:env_1/thr:thr_abc"))
        assertEquals(listOf("New notification"), shown())
        manager.cancelAll()
        secrets.writable = true
        GoatPushMessageHandler.onPushData(context, seal(key, 1003, "alert", "env:env_1/thr:thr_abc") { put("tsMs", System.currentTimeMillis() - 4_200_001) })
        GoatPushMessageHandler.onPushData(context, push + ("goat_seal_op" to "clear"))
        GoatPushMessageHandler.isAppInForeground = { true }
        GoatPushMessageHandler.onPushData(context, push)
        assertEquals("stale, a broken clear, in the foreground", emptyList<String>(), shown())
    }

    @Test fun structuralKeysMatchTheirThread() {
        val thread = "env:env_1/thr:thr_abc"
        assertEquals("$thread/req:req_42", SealedPushKeys.of("env_1", "thr_abc", "req_42"))
        assertTrue(SealedPushKeys.clearCovers(thread, "env:env_1/bot:main/thr:thr_abc"))
        assertFalse(SealedPushKeys.clearCovers(thread, "env:env_2/thr:thr_abc"))
        assertFalse(SealedPushKeys.clearCovers("$thread/req:a", "$thread/req:b"))
        assertTrue(SealedPushKeys.of("env_1", "a/b", null).startsWith("env:env_1/thr:h."))
    }

    private fun answer(ask: String, key: SealedPushKey, confirmed: Boolean): String = JSONObject(ask).let {
        JSONObject().put("type", "push_seal_key").put("reqId", it.getString("reqId")).put("environmentId", "env_1").put("accountId", it.getString("accountId"))
            .put("deviceId", it.getString("deviceId")).put("keyEpoch", key.epoch).put("kid", key.kid).put("confirmed", confirmed)
            .apply { if (!confirmed) put("pushSealKey", base64Url(key.root)) }.toString()
    }

    @Test fun aKeyIsStoredWithItsLedgerBeforeItIsConfirmed() {
        fun made(epoch: Long) = SealedPushKey("acct", "dev", "env_1", "mac", epoch, ByteArray(32) { epoch.toByte() })
        val provisioner = SealedPushProvisioner(store)
        val first = provisioner.begin("s1", "mac", "acct", "dev")!!
        assertFalse(JSONObject(first).has("knownKid"))
        assertNull("once per socket", provisioner.begin("s1", "mac", "acct", "dev"))
        assertNull("a kid that is not the key's", provisioner.receive("s1", "mac", JSONObject(answer(first, made(1), false)).put("kid", "A".repeat(22)).toString()))
        assertNull("another socket", provisioner.receive("s0", "mac", answer(first, made(1), false)))
        secrets.writable = false
        assertNull("not stored", provisioner.receive("s1", "mac", answer(first, made(1), false)))
        secrets.writable = true
        assertTrue(store.keys().isEmpty())
        val confirm = provisioner.receive("s1", "mac", answer(first, made(1), false))!!
        assertEquals(made(1).kid, JSONObject(confirm).getString("knownKid"))
        assertTrue(store.hasLedger(made(1).kid))
        assertNull(provisioner.receive("s1", "mac", answer(confirm, made(1), true)))
        for (epoch in 2L..3L) {
            val ask = provisioner.begin("s$epoch", "mac", "acct", "dev")!!
            assertEquals(made(epoch - 1).kid, JSONObject(ask).getString("knownKid"))
            val next = provisioner.receive("s$epoch", "mac", answer(ask, made(epoch), false))
            assertNotNull(next)
            provisioner.receive("s$epoch", "mac", answer(next!!, made(epoch), true))
        }
        assertEquals("the key before stays for alerts on their way", listOf(2L, 3L), store.keys().map { it.epoch }.sorted())
        assertFalse(store.hasLedger(made(1).kid))
        // The computer lost its keys and starts over: its new first key replaces the later ones it does not know.
        val over = SealedPushKey("acct", "dev", "env_1", "mac", 1, ByteArray(32) { 9 })
        val again = provisioner.begin("s9", "mac", "acct", "dev")!!
        provisioner.receive("s9", "mac", answer(provisioner.receive("s9", "mac", answer(again, over, false))!!, over, true))
        assertEquals(over.kid, JSONObject(provisioner.begin("s10", "mac", "acct", "dev")!!).getString("knownKid"))
        secrets.values.keys.removeAll { it.startsWith("push_seal.v1.ledger.") }
        assertFalse("a key without its ledger is not named", JSONObject(provisioner.begin("s4", "mac", "acct", "dev")!!).has("knownKid"))
        provisioner.forget("mac")
        assertTrue(store.keys().isEmpty())
    }

    /** phone_hello with push_seal/1, a relay registration, the key request and its confirmation, over the live client. */
    @Test fun aRegisteredPhoneAsksACapableComputerForItsKeyAndConfirmsIt() = runTest {
        val bridge = FakeNativeClientBridge()
        bridge.pushRegisterHandler = { _, _, _, _, _, _, _, _ -> true }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, secretStore = secrets,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), alertContext = context,
        )
        fun asks() = bridge.sentRawTextFrames.map { it.first to JSONObject(it.second) }.filter { it.second.optString("type") == "push_seal_key" }
        fun hello(capabilities: String) = bridge.emitInboundFrame(
            "env-1", "sock-1",
            """{"type":"phone_hello","environmentId":"env-1","label":"Mac","phoneId":"phone-42","hello":{"capabilities":[$capabilities]},
                "push":{"baseUrl":"https://push.example","accountId":"acct-1","entitlement":"ent-1"}}""",
        )
        hello("")
        runCurrent()
        (live as PushRegistrationClient).registerFcmPushToken("fcm-token-1")
        assertTrue("an older host is not asked", asks().isEmpty())

        hello("\"push_seal/1\"")
        runCurrent()
        live.registerFcmPushToken("fcm-token-1")
        val (socket, ask) = asks().single()
        assertEquals("sock-1", socket)
        assertEquals("acct-1", ask.getString("accountId"))
        assertEquals("phone-42", ask.getString("deviceId"))
        val key = SealedPushKey("acct-1", "phone-42", "env_1", "env-1", 1, ByteArray(32) { 7 })
        bridge.emitInboundFrame("env-1", "sock-1", answer(ask.toString(), key, confirmed = false))
        runCurrent()
        assertEquals(key.kid, asks().last().second.getString("knownKid"))
        assertEquals(key.kid, store.keys().single().kid)
        bridge.emitCloseDetail("env-1", "sock-1", 4401, "revoked", "unlisted")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-1", socketId = "sock-1",
                connected = false, attachmentEpoch = 1L, closeCode = 4401, revision = 1L,
            ),
        )
        runCurrent()
        assertTrue("the key of a computer that removed this phone is gone", store.keys().isEmpty())
        assertTrue(store.add(key))
        live.removeHost("env-1")
        assertTrue("an unpaired computer's key is gone", store.keys().isEmpty())
    }
}
