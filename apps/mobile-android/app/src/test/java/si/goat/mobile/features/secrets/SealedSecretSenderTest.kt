package si.goat.mobile.features.secrets

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLog
import si.goat.mobile.core.ffi.MachineKeys
import si.goat.mobile.core.ffi.PinProvenance
import si.goat.mobile.core.ffi.SecretSealException
import si.goat.mobile.core.transport.MachinePin
import si.goat.mobile.core.transport.MachinePinStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxSecretReply

/** When an answer may be sealed, and what happens to the value on the way. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SealedSecretSenderTest {
    private val canary = "canary-value-7731"
    private val seal = FakeSeal()
    private val store = FakeKeystore()
    private val pins = MachinePinStore(store)
    private val signer = FakeSigner()
    private val delivered = mutableListOf<JSONObject>()
    private val sender = SealedSecretSender(seal, pins, signer, { _, _, envelope -> delivered += envelope; SealedSendResult.Sent }, { 5L })
    private val request = SecretOfferBinding("thr", "req", "secret", null, null)
    private val offer = SecretIntakeOffer("told-by-the-offer", "thr", "req", "secret", null, null, Long.MAX_VALUE, "{}")
    private val answer = InboxSecretReply.Save(canary)

    private fun pin(keys: MachineKeys = studioKeys, provenance: PinProvenance = PinProvenance.SAS_VERIFIED) = assertTrue(pins.save(MachinePin(keys, provenance, "Studio", 1L)))

    private fun path(target: MachineKeys? = studioKeys, hub: MachineKeys = miniKeys, phoneId: String = "phone-at-mini") =
        SecretAnswerPath(SecretHub(hub.environmentId), target?.let { SecretPairedHost(it.nodeId, "Studio") }, hub.environmentId, "{}", SealingRoute(target, hub, phoneId))

    private fun state(path: SecretAnswerPath = path(), offer: SecretIntakeOffer? = this.offer) = sender.state(path, request, offer)

    private suspend fun send(path: SecretAnswerPath = path(), reply: InboxSecretReply = answer, mayLeave: () -> Boolean = { true }) =
        sender.send(path, request, offer, reply, "reason", mayLeave)

    private fun notSent(reason: SealedSendResult.Reason) = SealedSendResult.NotSent(reason)

    @Test
    fun everyConditionOfTheRouteRuleIsNeeded() {
        assertEquals(SealingState.NOT_CONFIRMED, state())
        for (provenance in PinProvenance.entries) {
            pin(provenance = provenance)
            assertEquals(SealingState.READY, state())
        }
        assertEquals(SealingState.NOT_NEEDED, state(SecretAnswerPath(target = SecretPairedHost("node-studio", "Studio"), transport = "env-studio")))
        assertEquals("no record with the exact id", SealingState.NOT_CONFIRMED, state(path(target = null)))
        assertEquals("the hub is not paired", SealingState.NOT_CONFIRMED, state(path().copy(sealing = null)))
        assertEquals("another key", SealingState.NOT_CONFIRMED, state(path(studioKeys.copy(noisePubB64 = "other"))))
        assertEquals("another record", SealingState.NOT_CONFIRMED, state(path(studioKeys.copy(environmentId = "env-other"))))
        assertEquals("same record", SealingState.HUB_IS_TARGET, state(path(hub = studioKeys)))
        assertEquals("same node", SealingState.HUB_IS_TARGET, state(path(hub = MachineKeys("env-x", "node-studio", "noise-x"))))
        assertEquals(SealingState.NO_OFFER, state(offer = null))
        seal.offerError = "BadSignature"
        assertEquals(SealingState.OFFER_REFUSED, state())
        seal.offerError = null
        assertEquals(SealingState.NO_KEY, state(path(phoneId = "")))
        signer.provisioned = false
        assertEquals(SealingState.NO_KEY, state())
    }

    @Test
    fun theOfferIsCheckedAgainstThePinAndNotAgainstItself() {
        pin()
        state()
        assertEquals("node-studio", seal.lastCheck!!.pinnedNodeId)
        assertEquals(listOf("thr", "req", "secret", null, null, 5L), seal.lastCheck!!.run { listOf(threadId, requestId, kind, delivery, canonicalOrigin, nowMs) })
    }

    @Test
    fun aPinThatIsDamagedOrOfAnUnknownKindDoesNotCount() {
        pin()
        val key = store.values.keys.single()
        val good = store.values.getValue(key)
        for (bad in listOf("", "{", good.replace("sas_verified", "account"), good.replace("noise-studio", ""), good.replace("node-studio", "node-x"))) {
            store.values[key] = bad
            assertEquals(bad, SealingState.NOT_CONFIRMED, state())
        }
    }

    @Test
    fun theValueIsSealedSignedAndSentOnce() = runTest {
        pin()
        signer.onSign = { assertTrue("the value is still there while the prompt is open", seal.plainIsWiped()) }
        assertEquals(SealedSendResult.Sent, send())
        assertEquals(JSONObject().put("type", "save").put("secret", canary).toString(), seal.plainText)
        assertEquals(listOf("prepare phone-at-mini", "finish", "discard"), seal.events)
        assertEquals("sealed", delivered.single().getString("ciphertext"))
        assertFalse(canary in delivered.toString() || canary in store.values.toString() || canary in signer.signed.toString())
        assertFalse(ShadowLog.getLogs().any { it.msg?.contains(canary) == true })
    }

    @Test
    fun aReferenceIsRefusedBeforeAnythingIsPrepared() = runTest {
        pin()
        assertEquals(notSent(SealedSendResult.Reason.REFERENCE), send(reply = InboxSecretReply.Reference("op", "op://canary/item/field")))
        assertNull(seal.lastPlain)
        assertTrue(seal.events.isEmpty() && signer.signed.isEmpty() && delivered.isEmpty())
    }

    @Test
    fun loginsAndCardsAreSealedToo() = runTest {
        pin()
        for (reply in listOf(InboxSecretReply.Login("jun", canary, ""), InboxSecretReply.Card(mapOf("number" to canary)))) assertEquals(SealedSendResult.Sent, send(reply = reply))
        assertEquals(2, delivered.size)
    }

    @Test
    fun aPromptThatFailsSendsNothingAndLeavesNothingBehind() = runTest {
        pin()
        val reasons = mapOf(
            "ERR_BIOMETRIC_CANCELLED" to SealedSendResult.Reason.CANCELLED, "ERR_BIOMETRIC_INVALIDATED" to SealedSendResult.Reason.KEY_REPLACED,
            "ERR_KEY_NOT_PROVISIONED" to SealedSendResult.Reason.KEY_REPLACED, "ERR_BIOMETRIC_LOCKOUT" to SealedSendResult.Reason.REFUSED,
        )
        for ((code, reason) in reasons) {
            seal.events.clear()
            signer.error = code
            assertEquals(notSent(reason), send())
            assertEquals(listOf("prepare phone-at-mini", "discard"), seal.events)
            assertTrue(seal.plainIsWiped())
        }
        assertTrue(delivered.isEmpty())
    }

    @Test
    fun theValueIsWipedWhenSealingFailsOrTheScreenGoesAway() = runTest {
        pin()
        seal.prepareError = SecretSealException.EXPIRED
        assertEquals(notSent(SealedSendResult.Reason.EXPIRED), send())
        assertTrue(seal.plainIsWiped())
        seal.prepareError = null
        seal.events.clear()
        val prompt = CompletableDeferred<Unit>()
        signer.onSign = { prompt.await() }
        val job = launch { send() }
        runCurrent()
        job.cancel()
        runCurrent()
        assertEquals(listOf("prepare phone-at-mini", "discard"), seal.events)
        assertTrue(seal.plainIsWiped() && delivered.isEmpty())
    }

    @Test
    fun whatChangedDuringTheCheckStopsTheAnswer() = runTest {
        assertEquals("the pin is gone", notSent(SealedSendResult.Reason.REFUSED), send())
        pin()
        assertEquals("the card is gone", notSent(SealedSendResult.Reason.CANCELLED), send(mayLeave = { false }))
        signer.provisioned = false
        assertEquals("the key is gone", notSent(SealedSendResult.Reason.KEY_REPLACED), send())
        signer.provisioned = true
        seal.offerError = "WrongRequest"
        assertEquals(notSent(SealedSendResult.Reason.REFUSED), send())
        assertTrue(delivered.isEmpty())
    }

    @Test
    fun onlyAReceiptCountsAsDelivered() = runTest {
        var connected = true
        var result: CoreValueResult<String> = CoreValueResult.Success("""{"secretReceipt":{"requestId":"req","outcome":"accepted"}}""")
        val calls = mutableListOf<Pair<String, JSONObject>>()
        val delivery = LiveEnvelopeDelivery("thr", { connected }) { transport, params, _ -> calls += transport to params; result }
        suspend fun send() = delivery.send(path().copy(machine = """{"nodeId":"env-studio"}"""), "req", JSONObject().put("ciphertext", "sealed"))
        assertEquals(SealedSendResult.Sent, send())
        val (transport, params) = calls.single()
        assertEquals("env-mini", transport)
        assertEquals(setOf("threadId", "requestId", "envelope", "machine"), params.keys().asSequence().toSet())
        for (unclear in listOf(
            CoreValueResult.Success("{}"), CoreValueResult.Success("not json"), CoreValueResult.Success("""{"secretReceipt":{"outcome":"later"}}"""),
            CoreValueResult.Failure("timeout"), CoreValueResult.Failure("gone", isUnavailable = true), CoreValueResult.Failure("x", errorCode = "unavailable"),
        )) {
            result = unclear
            assertEquals("$unclear", SealedSendResult.Unclear, send())
        }
        result = CoreValueResult.Failure("no", errorCode = "conflict")
        assertEquals(notSent(SealedSendResult.Reason.REFUSED), send())
        calls.clear()
        connected = false
        assertEquals(notSent(SealedSendResult.Reason.NOT_CONNECTED), send())
        assertTrue(calls.isEmpty())
    }
}
