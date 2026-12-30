package si.goat.mobile.core.transport

import java.io.ByteArrayOutputStream
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.b64UrlEncode
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.core.ffi.PinProvenance
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.secrets.FakeKeystore
import si.goat.mobile.features.secrets.FakeSigner

/** Which ways of getting to know a computer confirm its keys, and which never do. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MachinePinPairingTest {
    private val nowSec = 1_800_000_000L
    private val store = FakeKeystore()
    private val pins = MachinePinStore(store)
    private val fake = FakeNativeClientBridge()
    private val bodies = mutableListOf<JSONObject>()

    private val bridge = object : NativeClientBridge by fake {
        override fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String) =
            fake.pairOpen(dial, inviteSecretB64).copy(sasB64 = b64UrlEncode(ByteArray(32) { 9 }))
        override fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long): PenPairingHttpResponse {
            bodies += JSONObject(body)
            return PenPairingHttpResponse(200, """{"deviceId":"phone-1","environmentId":"env-studio","label":"Studio"}""")
        }
    }

    private fun TestScope.pairing(signer: ApprovalSigner? = null) = LiveGoatCoreClientPairing(
        bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store, onPairingState = {}, onHostPaired = {},
        onOpenManagedSocket = { _, _ -> }, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { nowSec * 1000L },
        approvalSigner = { signer },
    )

    /** [node] and [noise] stand for the two keys on the computer's screen. */
    private fun code(node: Int = 17, noise: Int = 49, invite: Int = 1): String {
        val out = ByteArrayOutputStream()
        out.write(2)
        out.write(ByteArray(16) { (it + node).toByte() })
        out.write(ByteArray(32) { (it + noise).toByte() })
        out.write(ByteArray(32) { (it + invite).toByte() })
        val expires = nowSec + 300L
        for (shift in listOf(24, 16, 8, 0)) out.write(((expires ushr shift) and 0xFF).toInt())
        out.write(0)
        out.write(1)
        out.write(byteArrayOf(4, 100, 64, 1, 22, (47021 ushr 8).toByte(), 47021.toByte()))
        return "goat2://pair?pen=" + b64UrlEncode(out.toByteArray())
    }

    private suspend fun LiveGoatCoreClientPairing.pair(code: String, source: PairingSource, agrees: Boolean? = null): PenPairingOutcome =
        runPenPairingForHost(code, source, { agrees ?: throw AssertionError("asked about new keys") }) {}

    private fun PenPairingOutcome.isPaired() = (this as? PenPairingOutcome.Finished)?.view is PenPairingView.Paired

    @Test
    fun aScannedCodeConfirmsTheComputerAndAPastedLinkDoesNot() = runTest {
        val pairing = pairing()
        assertTrue(pairing.pair(code(), PairingSource.LINK).isPaired())
        val host = pairing.allHosts().single()
        assertNull(pins.find(host.nodeId))
        // The camera reads the code of the same pairing afterwards.
        assertTrue(pairing.pair(code(), PairingSource.CAMERA).isPaired())
        val pin = pins.find(host.nodeId)!!
        assertEquals(host.machineKeys to PinProvenance.DIRECT_PAIRED, pin.keys to pin.provenance)
        assertEquals("Studio", pin.name)
    }

    @Test
    fun aCodeOfAnotherComputerIsRefusedBeforeAnythingIsDialled() = runTest {
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE, bridge = bridge, secretStore = store, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { nowSec * 1000L },
        )
        client.submitPairingLink(code())
        val host = client.pairingHost
        val dialled = fake.pairOpenCount
        assertNull(host.verifyPenRoute("env-studio", code(invite = 9), null))
        assertNotNull("another node", host.verifyPenRoute("env-studio", code(node = 80), null))
        assertNotNull("another Noise key", host.verifyPenRoute("env-studio", code(noise = 90), null))
        assertEquals(dialled, fake.pairOpenCount)
    }

    @Test
    fun aRestoredRecordStartsWithoutAPin() = runTest {
        pairing().pair(code(), PairingSource.LINK)
        assertNull(pins.find(pairing().loadPersistedHosts().single().nodeId))
    }

    @Test
    fun theAccountNeverMakesOrChangesAPin() = runTest {
        val pairing = pairing()
        fun admit(node: String, noise: String) =
            pairing.upsertCloudAdmittedHost("env-studio", node, "From the account", noise, "phone-2", listOf("wss://relay.example.test"), emptyList())
        fun saved() = pairing.allHosts().single { it.environmentId == "env-studio" }
        admit("node-a", "noise-a")
        assertTrue(store.values.keys.none { "machine-pin" in it })
        // Nobody confirmed this record, so the account may still correct it.
        admit("node-b", "noise-b")
        assertEquals("node-b", saved().nodeId)

        pairing.pair(code(), PairingSource.CAMERA)
        val confirmed = saved()
        val pin = pins.find(confirmed.nodeId)
        assertNotNull(pin)
        for ((node, noise) in listOf("node-x" to confirmed.remoteNoisePubB64, confirmed.nodeId to "noise-x", "node-x" to "noise-x")) {
            assertTrue(runCatching { admit(node, noise) }.isFailure)
            assertEquals("the new device id was saved beside the old keys", confirmed, saved())
        }
        pairing.mergeCloudMachineMetadata(confirmed.nodeId, "Renamed", "noise-x", listOf("wss://evil.example.test"), emptyList())
        assertEquals(confirmed, saved())

        // With the same keys an admission brings the new device id, and the confirmed name stays.
        admit(confirmed.nodeId, confirmed.remoteNoisePubB64)
        pairing.mergeCloudMachineMetadata(confirmed.nodeId, "Renamed", confirmed.remoteNoisePubB64, listOf("wss://other.example.test"), emptyList())
        assertEquals(listOf("phone-2", "Studio", listOf("wss://other.example.test")), saved().run { listOf(deviceId, label, relays) })
        assertEquals(confirmed.machineKeys, saved().machineKeys)
        assertEquals(pin, pins.find(confirmed.nodeId))
    }

    @Test
    fun otherKeysForAConfirmedComputerNeedAYes() = runTest {
        val pairing = pairing()
        pairing.pair(code(), PairingSource.CAMERA)
        val old = pairing.allHosts().single()
        for (source in PairingSource.entries) {
            val refused = pairing.pair(code(node = 80, noise = 90, invite = 5), source, agrees = false)
            assertEquals(PenPairingView.NotPaired(LiveGoatCoreClientPairing.KEYS_CHANGED_REASON), (refused as PenPairingOutcome.Finished).view)
            assertEquals(old, pairing.allHosts().single())
            assertNotNull(pins.find(old.nodeId))
        }
        // A link may replace the record after a yes, and then nobody confirmed the new keys.
        assertTrue(pairing.pair(code(node = 80, noise = 90, invite = 6), PairingSource.LINK, agrees = true).isPaired())
        val new = pairing.allHosts().single()
        assertFalse(new.nodeId == old.nodeId)
        assertTrue(pins.find(old.nodeId) == null && pins.find(new.nodeId) == null)
        assertTrue(pairing.pair(code(node = 80, noise = 91, invite = 7), PairingSource.CAMERA).isPaired())
        assertEquals(pairing.allHosts().single().machineKeys, pins.find(new.nodeId)!!.keys)
    }

    @Test
    fun thePinGoesBeforeTheComputer() = runTest {
        val pairing = pairing()
        pairing.pair(code(), PairingSource.CAMERA)
        val host = pairing.allHosts().single()
        store.writable = false
        assertTrue(runCatching { pairing.removeHost(host.environmentId) }.isFailure)
        assertEquals(listOf(host), pairing.allHosts())
        store.writable = true
        assertTrue(pairing.removeHost(host.environmentId))
        assertNull(pins.find(host.nodeId))
    }

    @Test
    fun pairingRegistersTheKeyOfThisPhoneWhenItCan() = runTest {
        val signer = FakeSigner(provisioned = false)
        val pairing = pairing(signer)
        pairing.pair(code(), PairingSource.CAMERA)
        pairing.pair(code(invite = 3), PairingSource.CAMERA)
        assertEquals(1, signer.made)
        assertEquals(1, bodies.map { it.getString("signPub") }.toSet().size)
        assertTrue(bodies.all { it.getString("signPubProof").isNotEmpty() })

        for (unable in listOf(null, FakeSigner(biometrics = false), FakeSigner().apply { error = "ERR_BIOMETRIC_CANCELLED" })) {
            bodies.clear()
            val outcome = pairing(unable).pair(code(invite = 4), PairingSource.CAMERA)
            assertTrue("$outcome", outcome.isPaired())
            assertFalse(bodies.single().has("signPub") || bodies.single().has("signPubProof"))
        }
    }
}
