package si.goat.mobile.features.secrets

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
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
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.PinProvenance
import si.goat.mobile.core.ffi.SecretSealException
import si.goat.mobile.core.transport.MachinePinStore
import si.goat.mobile.core.transport.PairingKeyProof
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.PhoneApprovalContext

/** The check with six digits, and the registration of this phone's key. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MachineCheckTest {
    private val key43 = "A".repeat(43)
    private val seal = FakeSeal()
    private val store = FakeKeystore()
    private val pins = MachinePinStore(store)
    private var now = 1_000L

    private inner class Calls : MachineCheckCalls {
        val sent = mutableListOf<String>()
        var session: SessionKeys? = SessionKeys("noise-studio", "phone-noise")
        var start: MachineCheckAnswer = MachineCheckAnswer.Reply(JSONObject("""{"step":"opened","runId":"run_1","hostSignPub":"$key43","hostNoisePub":"$key43","commit":"$key43","expiresAt":9}"""))
        var reveal: MachineCheckAnswer = MachineCheckAnswer.Reply(JSONObject("""{"step":"revealed","nonce":"$key43"}"""))
        override suspend fun connect(environmentId: String) = session.also { assertEquals("env-studio", environmentId) }
        override suspend fun send(environmentId: String, request: JSONObject): MachineCheckAnswer {
            assertEquals("env-studio", environmentId)
            sent += request.getString("op")
            return when (sent.last()) {
                "start" -> start
                "reveal" -> reveal.also { assertEquals("run_1" to "phone-nonce", request.getString("runId") to request.getString("nonce")) }
                else -> MachineCheckAnswer.Reply(JSONObject("""{"step":"ended"}"""))
            }
        }
    }

    private val calls = Calls()
    private fun session() = MachineCheckSession("Studio", studioKeys, calls, seal, pins) { now }

    @Test
    fun onlyATapOnMatchConfirmsTheComputer() = runTest {
        val session = session()
        session.start()
        assertEquals(MachineCheckState.Compare("482910", 1_000L + MACHINE_CHECK_TTL_MS), session.state)
        assertEquals(studioKeys to ("noise-studio" to "phone-noise"), seal.lastSaved to seal.sessionKeys)
        assertNull(pins.find("node-studio"))
        session.confirm()
        assertEquals(MachineCheckState.Confirmed, session.state)
        val pin = pins.find("node-studio")!!
        assertEquals(listOf(studioKeys, PinProvenance.SAS_VERIFIED, "Studio", 1_000L), listOf(pin.keys, pin.provenance, pin.name, pin.confirmedAtMs))
        assertEquals(listOf("start", "reveal", "end"), calls.sent)
        assertTrue("closed" in seal.events)
    }

    @Test
    fun differentDigitsTheEndOfTheTimeAndClosingConfirmNothing() = runTest {
        val ends = mapOf<MachineCheckProblem?, suspend (MachineCheckSession) -> Unit>(
            MachineCheckProblem.DIFFERENT to { it.differ() }, MachineCheckProblem.EXPIRED to { it.expire() }, null to { it.end() },
        )
        for ((problem, end) in ends) {
            calls.sent.clear()
            val session = session().also { it.start() }
            end(session)
            if (problem != null) assertEquals(MachineCheckState.Stopped(problem), session.state)
            session.confirm()
            assertEquals("end", calls.sent.last())
            assertTrue(store.values.isEmpty())
        }
    }

    @Test
    fun everyRefusalSaysWhatToDo() = runTest {
        val codes = mapOf(
            "failed_precondition" to MachineCheckProblem.WINDOW_CLOSED, "conflict" to MachineCheckProblem.BUSY,
            "resource_exhausted" to MachineCheckProblem.TOO_MANY, "unavailable" to MachineCheckProblem.NOT_AVAILABLE,
            "permission_denied" to MachineCheckProblem.NOT_AVAILABLE, "invalid_request" to MachineCheckProblem.FAILED, null to MachineCheckProblem.FAILED,
        )
        for ((code, problem) in codes) {
            calls.start = MachineCheckAnswer.Refused(code)
            assertEquals(MachineCheckState.Stopped(problem), session().also { it.start() }.state)
        }
        calls.start = MachineCheckAnswer.Unreachable
        assertEquals(MachineCheckState.Stopped(MachineCheckProblem.OFFLINE), session().also { it.start() }.state)
        calls.session = null
        calls.sent.clear()
        assertEquals(MachineCheckState.Stopped(MachineCheckProblem.OFFLINE), session().also { it.start() }.state)
        assertTrue("asked without a connection of its own", calls.sent.isEmpty())
    }

    @Test
    fun aCheckThatIsOverOrOfAnotherComputerEndsTheRun() = runTest {
        calls.reveal = MachineCheckAnswer.Refused("failed_precondition")
        assertEquals(MachineCheckState.Stopped(MachineCheckProblem.EXPIRED), session().also { it.start() }.state)
        assertEquals("end", calls.sent.last())
        seal.checkError = SecretSealException.OTHER_MACHINE
        assertEquals(MachineCheckState.Stopped(MachineCheckProblem.OTHER_MACHINE), session().also { it.start() }.state)
        assertFalse(MachineCheckProblem.OTHER_MACHINE.canRetry)
        assertTrue(store.values.isEmpty())
    }

    @Test
    fun aMatchThatCannotBeSavedIsNotAConfirmation() = runTest {
        store.writable = false
        val session = session().also { it.start() }
        session.confirm()
        assertEquals(MachineCheckState.Stopped(MachineCheckProblem.SAVE_FAILED), session.state)
    }

    private fun host(env: String, node: String, noise: String) = PersistedPairedHost(env, env, node, noise, "phone", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)

    @Test
    fun theCardChecksTheExactTargetOverItsOwnConnection() = runTest {
        val paired = listOf(host("env-mini", "node-mini", "noise-mini"), host("env-studio", "node-studio", "noise-studio"))
        val asked = mutableListOf<String>()
        val checks = LiveMachineChecks({ paired }, pins, seal, calls) { asked += it; true }
        val behindHub = secretAnswerPath("env-mini", JSONObject().put("nodeId", "env-studio"), paired)
        assertTrue(checks.isOffered(behindHub))
        assertEquals(listOf("env-studio"), asked)
        checks.session(behindHub)!!.also { it.start(); it.confirm() }
        // The pin does not make a hub in front of the computer safe on its own.
        assertFalse(checks.isConfirmed(behindHub))
        assertTrue(checks.isConfirmed(secretAnswerPath("env-studio", null, paired)))
        assertFalse(checks.isConfirmed(secretAnswerPath("env-mini", null, paired)))
        for (path in listOf(
            secretAnswerPath("env-mini", JSONObject().put("nodeId", "node-studio"), paired), secretAnswerPath("env-mini", JSONObject().put("nodeId", "env-mini"), paired),
            secretAnswerPath("env-unknown", null, paired),
        )) {
            assertFalse(checks.isOffered(path))
            assertNull(checks.session(path))
        }
    }

    private inner class Hub(vararg answers: KeyBindAnswer) : SealingSetupCalls {
        val answers = ArrayDeque(answers.toList())
        val requests = mutableListOf<BindApprovalKeyRequest>()
        var context: PhoneApprovalContext? = PhoneApprovalContext("acct", "mesh", "phone", key43)
        override suspend fun phoneContext(hubEnvironmentId: String) = context
        override suspend fun bind(hubEnvironmentId: String, request: BindApprovalKeyRequest) = answers.removeFirst().also { requests += request }
    }

    private suspend fun setup(hub: Hub, signer: FakeSigner = FakeSigner()) = SealingSetup(hub, signer).also { it.start("env-mini", "reason") }.state

    @Test
    fun theKeyIsRegisteredAndNeverReplaced() = runTest {
        val signer = FakeSigner(provisioned = false)
        val hub = Hub(KeyBindAnswer.Waits, KeyBindAnswer.SameKey)
        assertEquals(SealingSetupState.WAITS_FOR_APPROVAL, setup(hub, signer))
        assertEquals(SealingSetupState.ALREADY_DONE, setup(hub, signer))
        assertEquals("a second setup made another key", 1, signer.made)
        assertEquals(1, hub.requests.map { it.signPub }.toSet().size)

        val later = Hub(KeyBindAnswer.Refused("pairing_gen_mismatch", 3L), KeyBindAnswer.Waits)
        assertEquals(SealingSetupState.WAITS_FOR_APPROVAL, setup(later))
        assertEquals(listOf(0L, 3L), later.requests.map { it.pairingGen })
        val endless = Hub(KeyBindAnswer.Refused("pairing_gen_mismatch", 3L), KeyBindAnswer.Refused("pairing_gen_mismatch", 4L))
        assertEquals(SealingSetupState.FAILED, setup(endless))
    }

    @Test
    fun aSetupThatCannotGoOnSaysWhy() = runTest {
        assertEquals(SealingSetupState.PAIR_AGAIN, setup(Hub(KeyBindAnswer.Refused("already_bound", null))))
        assertEquals(SealingSetupState.PAIR_AGAIN, setup(Hub().apply { context = null }))
        assertEquals(SealingSetupState.FAILED, setup(Hub(KeyBindAnswer.Unreachable)))
        assertEquals(SealingSetupState.NO_BIOMETRICS, setup(Hub(), FakeSigner(biometrics = false)))
        assertEquals(SealingSetupState.IDLE, setup(Hub(), FakeSigner().apply { error = "ERR_BIOMETRIC_CANCELLED" }))
        assertEquals(SealingSetupState.FAILED, setup(Hub(), FakeSigner().apply { error = "ERR_BIOMETRIC_LOCKOUT" }))
    }

    @Test
    fun aClosedCardDoesNotLeaveTheSetupRunning() = runTest {
        val never = CompletableDeferred<Unit>()
        val setup = SealingSetup(Hub(), FakeSigner().apply { onSign = { never.await() } })
        val job = launch(start = CoroutineStart.UNDISPATCHED) { setup.start("env-mini", "reason") }
        assertEquals(SealingSetupState.WORKING, setup.state)
        job.cancel()
        runCurrent()
        assertEquals(SealingSetupState.IDLE, setup.state)
    }

    @Test
    fun pairingRegistersAKeyOnlyWhenThePersonAgrees() = runTest {
        suspend fun proof(signer: FakeSigner, sas: String = key43) = PairingKeyProof.create(signer, key43, sas, "reason")
        val signer = FakeSigner(provisioned = false)
        val first = proof(signer)!!
        assertEquals(first.signPub, proof(signer)!!.signPub)
        assertEquals("the second pairing keeps the key", 1, signer.made)
        assertNull(proof(FakeSigner(biometrics = false)))
        assertNull(proof(FakeSigner().apply { error = "ERR_BIOMETRIC_CANCELLED" }))
        assertNull("no proof over a number of another size", proof(FakeSigner(), sas = ApprovalCodec.encode(ByteArray(6))))
        assertNull(PairingKeyProof.create(FakeSigner().apply { onSign = { CompletableDeferred<Unit>().await() } }, key43, key43, "reason"))
    }
}
