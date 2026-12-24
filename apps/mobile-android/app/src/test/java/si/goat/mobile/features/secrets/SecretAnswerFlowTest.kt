package si.goat.mobile.features.secrets

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.threads.detail.encodeSecretAnswerJson
import si.goat.mobile.features.threads.detail.isSecretReplyValid

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SecretAnswerFlowTest {
    private class MemoryStore(var writable: Boolean = true) : SecureSecretStore {
        val values = HashMap<String, String>()
        override fun getString(key: String) = values[key]
        override fun putString(key: String, value: String) = writable.also { if (it) values[key] = value }
        override fun remove(key: String) = values.remove(key) != null
        override fun contains(key: String) = key in values
    }

    private class Calls(var intake: SecretIntakeResult) : SecretVaultCalls {
        var asked = 0
        var save: SecretSaveResult = SecretSaveResult.Saved("sec_1")
        val saves = mutableListOf<String>()
        override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply) = CoreActionResult.Accepted
        override suspend fun openIntake(path: SecretAnswerPath, requestId: String) = intake.also { asked++ }
        override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String): SecretSaveResult {
            saves += "$name|$value|$domain|$clientRequestId"
            return save
        }
    }

    private val sent = mutableListOf<InboxSecretReply>()
    private val ways = mutableListOf<SecretAnswerPath?>()
    private val memory = MemoryStore()
    private val trust = SecretHostTrust(memory)
    private val binding = SecretOfferBinding("thr", "req", "secret", null, "https://a.com")
    private val studio = SecretPairedHost("host", "Studio")
    private val mini = SecretHub("mini", "Mini")

    private fun reported(tier: SecretRouteTrustTier, machine: String = "Studio", vault: Boolean = false, offer: SecretIntakeOffer? = null) =
        SecretIntakeResult.Reported(SecretRouteTrust(tier, machine), vault, offer)

    private fun offer(requestId: String = "req", hostId: String = "host") =
        SecretIntakeOffer(hostId, "thr", requestId, "secret", null, "https://a.com", Long.MAX_VALUE, "{}")

    private fun flow(connections: SecretCardConnections, kind: InboxSecretKind = InboxSecretKind.SECRET, value: String? = "typed-value"): SecretAnswerFlow {
        val store = PendingComposerSecretsStore({ 0L }) { _, _ -> }
        val draft = store.draft(SecretRequestKey("env::thr", "req"), kind)
        store.openRequest(draft) { true }
        if (value != null) draft.fill(SecretRequestDraft.FIELD_SECRET, value)
        return SecretAnswerFlow(draft, "Deploy token", connections, send = { reply, path -> sent += reply; ways += path })
    }

    /** Stands for the real sender, which SealedSecretSenderTest covers. */
    private class Sender(var state: SealingState = SealingState.READY, var result: SealedSendResult = SealedSendResult.Sent) : SecretEnvelopeSender {
        val sealed = mutableListOf<InboxSecretReply>()
        override fun state(path: SecretAnswerPath, request: SecretOfferBinding?, offer: SecretIntakeOffer?) =
            if (path.hub == null) SealingState.NOT_NEEDED else if (state == SealingState.READY && offer == null) SealingState.NO_OFFER else state
        override suspend fun send(
            path: SecretAnswerPath, request: SecretOfferBinding, offer: SecretIntakeOffer, reply: InboxSecretReply, reason: String, mayLeave: () -> Boolean,
        ): SealedSendResult {
            if (result is SealedSendResult.NotSent) return result
            if (!mayLeave()) return SealedSendResult.NotSent(SealedSendResult.Reason.CANCELLED)
            sealed += reply
            return result
        }
    }

    private class Checks(var offered: Boolean = true, var confirmed: Boolean = false) : MachineChecks {
        override fun isOffered(path: SecretAnswerPath) = offered
        override fun isConfirmed(path: SecretAnswerPath) = confirmed && path.hub == null
        override fun session(path: SecretAnswerPath): MachineCheckSession? = null
    }

    private fun connections(calls: SecretVaultCalls?, throughHub: Boolean = false, sender: SecretEnvelopeSender? = null, checks: MachineChecks? = null) =
        SecretCardConnections(
            context = SecretVaultContext(canonicalOrigin = "https://a.com"),
            calls = calls, hostTrust = trust, binding = binding, path = { SecretAnswerPath(if (throughHub) mini else null, studio) }, envelopeSender = sender, machineChecks = checks,
        )

    @Test
    fun withoutConnectionsTheCardAnswersAsBefore() = runTest {
        val flow = flow(SecretCardConnections())
        assertEquals(SecretRouteTrustTier.NOT_CONNECTED, flow.context.route.tier)
        flow.rememberTarget()
        flow.submitDraft()
        assertEquals("typed-value", sent.single().fields["secret"])
        assertEquals(SecretSubmission.AWAITING, flow.draft.submission)
        flow.submitDraft()
        assertEquals(1, sent.size)
    }

    @Test
    fun nothingLeavesOnALockedRoute() = runTest {
        val locked = listOf(SecretIntakeResult.Failed, reported(SecretRouteTrustTier.UNVERIFIED), reported(SecretRouteTrustTier.DIRECT_UNPINNED_SAS))
        for (result in locked) {
            val flow = flow(connections(Calls(result)))
            assertTrue(flow.context.inputLocked)
            flow.check()
            assertTrue(flow.context.inputLocked)
            flow.submitDraft()
            flow.submitChoice(VaultChoiceItem("id", "name"))
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aRouteThatChangedStopsTheAnswerUntilReviewed() = runTest {
        val calls = Calls(reported(SecretRouteTrustTier.LOCAL))
        val flow = flow(connections(calls))
        flow.check()
        flow.rememberTarget()
        calls.intake = reported(SecretRouteTrustTier.HUB_WEB_RELAYED)
        flow.submitDraft()
        assertTrue(sent.isEmpty() && flow.routeChanged && flow.draft.hasValue)
        flow.submitDraft()
        assertTrue(sent.isEmpty())
        flow.acceptRouteChange()
        flow.submitDraft()
        assertEquals(1, sent.size)
    }

    @Test
    fun anotherMachineBehindAHubCountsAsAChange() = runTest {
        val calls = Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, "Studio"))
        val flow = flow(connections(calls).copy(path = { SecretAnswerPath(mini, null) }))
        flow.check()
        flow.trustHub()
        flow.rememberTarget()
        assertFalse(flow.context.inputLocked)
        calls.intake = reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, "Laptop")
        flow.submitDraft()
        assertTrue(sent.isEmpty() && flow.routeChanged)
    }

    @Test
    fun aChoiceIsAlsoStoppedByAChangedRoute() = runTest {
        val calls = Calls(reported(SecretRouteTrustTier.LOCAL))
        val flow = flow(connections(calls), value = null)
        flow.check()
        calls.intake = reported(SecretRouteTrustTier.HUB_WEB_RELAYED)
        flow.submitChoice(VaultChoiceItem("item-1", "Work"))
        assertTrue(sent.isEmpty() && flow.routeChanged)
        flow.acceptRouteChange()
        flow.submitChoice(VaultChoiceItem("item-1", "Work"))
        val answer = encodeSecretAnswerJson(sent.single())
        assertEquals("reference", answer.getString("type"))
        assertEquals("local_vault", answer.getJSONObject("reference").getString("provider"))
        assertEquals("item-1", answer.getJSONObject("reference").getString("reference"))
    }

    @Test
    fun anOldHostIsNeutralDirectlyAndLockedBehindAHub() = runTest {
        val direct = flow(connections(Calls(SecretIntakeResult.Unsupported)))
        direct.check()
        assertEquals(SecretRouteTrustTier.NOT_REPORTED, direct.context.route.tier)
        assertFalse(direct.context.inputLocked)

        val hub = flow(connections(Calls(SecretIntakeResult.Unsupported), throughHub = true))
        hub.check()
        assertEquals(SecretRouteTrustTier.HUB_NOT_SEALED, hub.context.route.tier)
        hub.submitDraft()
        assertTrue(sent.isEmpty())
        hub.trustHub()
        assertEquals(SecretRouteTrustTier.HUB_TRUSTED, hub.context.route.tier)
        hub.submitDraft()
        assertEquals(1, sent.size)
        // The trust was for that card only.
        assertTrue(flow(connections(Calls(SecretIntakeResult.Unsupported), throughHub = true)).also { it.check() }.context.inputLocked)
    }

    @Test
    fun aSealedHubRouteIsNotClaimedWhileThisPhoneCannotSeal() = runTest {
        val calls = Calls(reported(SecretRouteTrustTier.HUB_FORWARDED_SEALED, offer = offer()))
        val plain = flow(connections(calls, throughHub = true)).also { it.check() }
        assertEquals(SecretRouteTrustTier.HUB_NOT_SEALED, plain.context.route.tier)
        plain.submitDraft()
        assertTrue(sent.isEmpty() && plain.context.inputLocked)
        val sealing = flow(connections(calls, throughHub = true, sender = Sender())).also { it.check() }
        assertEquals(SecretRouteTrustTier.HUB_FORWARDED_SEALED, sealing.context.route.tier)
    }

    @Test
    fun aHubNeverPassesAsASafeRoute() = runTest {
        val claims = listOf(
            SecretRouteTrustTier.LOCAL, SecretRouteTrustTier.DIRECT_ENCRYPTED, SecretRouteTrustTier.PEN_RELAY_SEALED,
            SecretRouteTrustTier.HUB_WEB_RELAYED, SecretRouteTrustTier.NOT_REPORTED,
        )
        for (claim in claims) {
            val flow = flow(connections(Calls(reported(claim)), throughHub = true)).also { it.check() }
            assertEquals("$claim", SecretRouteTrustTier.HUB_NOT_SEALED, flow.context.route.tier)
            assertEquals("Mini", flow.context.route.hubName)
            flow.submitDraft()
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aHubCannotPassARequestOffAsItsOwn() = runTest {
        val calls = Calls(reported(SecretRouteTrustTier.HUB_FORWARDED_SEALED, machine = "Studio", offer = offer(hostId = "hub-node")))
        val hubAsTarget = SecretAnswerPath(hub = null, target = SecretPairedHost("hub-node", "Mini"))
        for (sender in listOf(null, Sender())) {
            val flow = flow(connections(calls, sender = sender).copy(path = { hubAsTarget })).also { it.check() }
            assertEquals(SecretRouteTrustTier.UNVERIFIED, flow.context.route.tier)
            flow.submitDraft()
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aDirectConnectionGoesByItsPairedName() = runTest {
        for (tier in SecretRouteTrustTier.entries) {
            val claim = SecretIntakeResult.Reported(SecretRouteTrust(tier, targetMachine = "Bank Mac", hubName = "Bank Hub"), false)
            val flow = flow(connections(Calls(claim))).also { it.check() }
            assertEquals("$tier", "Studio", flow.context.route.targetMachine)
            assertEquals("$tier", "Studio", flow.context.route.hubName)
            val unknown = flow(connections(Calls(claim)).copy(path = { SecretAnswerPath() })).also { it.check() }
            assertNull("$tier", unknown.context.route.targetMachine)
            assertNull("$tier", unknown.context.route.hubName)
        }
    }

    @Test
    fun aHubInFrontOfAnUnpairedComputerCanAlwaysReadTheAnswer() = runTest {
        val sender = Sender(SealingState.NOT_CONFIRMED)
        val results = listOf(
            reported(SecretRouteTrustTier.HUB_FORWARDED_SEALED, offer = offer()), reported(SecretRouteTrustTier.LOCAL), SecretIntakeResult.Unsupported,
        )
        for (result in results) {
            val flow = flow(connections(Calls(result), sender = sender).copy(path = { SecretAnswerPath(mini, null) })).also { it.check() }
            assertEquals("$result", SecretRouteTrustTier.HUB_NOT_SEALED, flow.context.route.tier)
            flow.submitDraft()
            assertTrue(sent.isEmpty())
            flow.trustHub()
            flow.submitDraft()
            assertEquals(1, sent.size)
            sent.clear()
        }
        assertTrue(sender.sealed.isEmpty())
    }

    @Test
    fun aHubIsSealedOffOnlyWithAnOfferFromThePairedComputer() = runTest {
        val sender = Sender()
        for (claim in listOf(SecretRouteTrustTier.LOCAL, SecretRouteTrustTier.HUB_FORWARDED_SEALED)) {
            val flow = flow(connections(Calls(reported(claim, offer = offer())), throughHub = true, sender = sender)).also { it.check() }
            assertEquals(SecretRouteTrustTier.HUB_FORWARDED_SEALED, flow.context.route.tier)
        }
        // What a hub says about the computer behind it is not kept either.
        assertFalse(trust.hasOfferedSealing("host"))
        val old = flow(connections(Calls(SecretIntakeResult.Unsupported), throughHub = true, sender = sender)).also { it.check() }
        assertEquals(SecretRouteTrustTier.HUB_NOT_SEALED, old.context.route.tier)
    }

    @Test
    fun anOfferFromAnotherComputerIsRefused() = runTest {
        for (sender in listOf(null, Sender())) {
            for (throughHub in listOf(false, true)) {
                val calls = Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, offer = offer(hostId = "other")))
                val flow = flow(connections(calls, throughHub, sender)).also { it.check() }
                assertEquals(SecretRouteTrustTier.UNVERIFIED, flow.context.route.tier)
                flow.trustHub()
                flow.submitDraft()
            }
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun anOfferThatCannotBeReadLocksTheInput() = runTest {
        val unreadable = SecretIntakeResult.Reported(SecretRouteTrust(SecretRouteTrustTier.LOCAL), phoneVaultCreate = false, offerUnreadable = true)
        for (throughHub in listOf(false, true)) {
            val flow = flow(connections(Calls(unreadable), throughHub)).also { it.check() }
            flow.trustHub()
            flow.submitDraft()
            assertEquals(SecretRouteTrustTier.UNVERIFIED, flow.context.route.tier)
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun theAnswerTakesTheWayThatWasChecked() = runTest {
        val path = SecretAnswerPath(null, studio, transport = "env-studio")
        val flow = flow(connections(Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED))).copy(path = { path })).also { it.check() }
        flow.submitDraft()
        assertEquals(1, sent.size)
        assertEquals(listOf<SecretAnswerPath?>(path), ways)
    }

    @Test
    fun aComputerThePhoneNeverPairedWithCannotBeSwapped() = runTest {
        fun behindMini(id: String) = SecretAnswerPath(mini, null, transport = "mini", machine = """{"nodeId":"$id"}""")
        for ((first, second) in listOf(behindMini("a") to behindMini("b"), SecretAnswerPath(transport = "a") to SecretAnswerPath(transport = "b"))) {
            var path = first
            val flow = flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL))).copy(path = { path })).also { it.check() }
            flow.trustHub()
            flow.rememberTarget()
            assertFalse(flow.context.inputLocked)
            path = second
            flow.submitDraft()
            assertTrue(sent.isEmpty() && flow.routeChanged && flow.draft.hasValue)
        }
    }

    @Test
    fun aReportAboutAWayThatIsGoneDoesNotCount() = runTest {
        var path = SecretAnswerPath(null, studio, transport = "env-studio")
        val calls = object : SecretVaultCalls {
            override suspend fun openIntake(path: SecretAnswerPath, requestId: String) =
                reported(SecretRouteTrustTier.DIRECT_ENCRYPTED).also { moved() }
            override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String) = SecretSaveResult.Failed
            override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply) = CoreActionResult.Accepted
            fun moved() { path = SecretAnswerPath(mini, studio, transport = "mini", machine = "{}") }
        }
        val flow = flow(connections(calls).copy(path = { path })).also { it.check() }
        assertEquals(SecretRouteTrustTier.CHECK_FAILED, flow.context.route.tier)
        flow.submitDraft()
        // The next check is about the way that is now in use.
        assertEquals(SecretRouteTrustTier.CHECK_FAILED, flow.context.route.tier)
        flow.check()
        assertEquals(SecretRouteTrustTier.HUB_NOT_SEALED, flow.context.route.tier)
        assertTrue(sent.isEmpty())
    }

    @Test
    fun anotherPairedComputerIsARouteChange() = runTest {
        var target = studio
        val flow = flow(connections(Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED))).copy(path = { SecretAnswerPath(null, target) })).also { it.check() }
        flow.rememberTarget()
        target = SecretPairedHost("host-2", "Studio")
        flow.submitDraft()
        assertTrue(sent.isEmpty() && flow.routeChanged)
    }

    @Test
    fun trustInOneHubDoesNotCoverAnother() = runTest {
        var hub: SecretHub? = SecretHub("a", "Mini")
        val flow = flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL))).copy(path = { SecretAnswerPath(hub, studio) })).also { it.check() }
        flow.trustHub()
        flow.rememberTarget()
        assertFalse(flow.context.inputLocked)
        hub = SecretHub("b", "Laptop")
        flow.submitDraft()
        assertTrue(sent.isEmpty() && flow.context.inputLocked && flow.draft.hasValue)
        // Falling back to a direct connection is a change too.
        hub = null
        flow.submitDraft()
        assertTrue(sent.isEmpty())
    }

    @Test
    fun theRouteIsCheckedAgainAfterASave() = runTest {
        var hub: SecretHub? = null
        val calls = object : SecretVaultCalls {
            override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply) = CoreActionResult.Accepted
            override suspend fun openIntake(path: SecretAnswerPath, requestId: String) = reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, vault = true)
            override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String): SecretSaveResult {
                hub = SecretHub("a", "Mini")
                return SecretSaveResult.Saved("sec_1")
            }
        }
        val flow = flow(connections(calls).copy(path = { SecretAnswerPath(hub, studio) })).also { it.check() }
        flow.rememberTarget()
        flow.draft.saveToVault = true
        flow.submitDraft()
        assertTrue(sent.isEmpty() && flow.context.inputLocked)
    }

    @Test
    fun aReplacedFlowSendsNothing() = runTest {
        val gate = CompletableDeferred<Unit>()
        val calls = object : SecretVaultCalls {
            override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply) = CoreActionResult.Accepted
            override suspend fun openIntake(path: SecretAnswerPath, requestId: String) = reported(SecretRouteTrustTier.LOCAL).also { gate.await() }
            override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String) = SecretSaveResult.Failed
        }
        val flow = flow(connections(calls))
        val check = launch { flow.check() }
        gate.complete(Unit)
        check.join()
        val submit = launch { flow.submitDraft() }
        flow.retire()
        submit.join()
        assertTrue(sent.isEmpty())
    }

    @Test
    fun anUnreadableAddressInTheOfferLocksTheInput() = runTest {
        val missing = SecretIntakeOffer("host", "thr", "req", "secret", null, null, Long.MAX_VALUE, "{}")
        assertTrue(flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL, offer = missing)))).also { it.check() }.context.inputLocked)
        val bad = SecretIntakeOffer("host", "thr", "req", "secret", null, "https://bank.com@evil.com", Long.MAX_VALUE, "{}")
        val blank = parseSecretIntake(
            org.json.JSONObject("""{"routeTrust":{"kind":"local"},"offer":{"meta":{"hostId":"host","threadId":"thr","requestId":"req","kind":"secret","canonicalOrigin":"","expiresAt":9,"version":1,"suite":"s","intakePub":"${"k".repeat(43)}"},"hostSignPub":"${"p".repeat(43)}","hostSig":"${"g".repeat(86)}"}}"""),
        ).offer!!
        for (offer in listOf(bad, blank)) {
            val connections = connections(Calls(reported(SecretRouteTrustTier.LOCAL, offer = offer))).copy(context = SecretVaultContext())
            assertTrue(flow(connections).also { it.check() }.context.inputLocked)
        }
    }

    @Test
    fun aNumberThatCannotBeShownIsNotAskedFor() = runTest {
        val calls = Calls(reported(SecretRouteTrustTier.DIRECT_UNPINNED_SAS))
        assertTrue(flow(connections(calls)).also { it.check() }.cannotCompareNumber)
        val scanOnly = flow(connections(calls, checks = Checks(offered = false))).also { it.check() }
        assertTrue(scanOnly.cannotCompareNumber && scanOnly.canScanMachine && !scanOnly.canCheckMachine)
        val both = flow(connections(calls, checks = Checks())).also { it.check() }
        assertTrue(both.canCheckMachine && !both.cannotCompareNumber)
    }

    @Test
    fun anOfferForAnotherAddressLocksTheInput() = runTest {
        val other = SecretIntakeOffer("host", "thr", "req", "secret", null, "https://b.com", Long.MAX_VALUE, "{}")
        val flow = flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL, offer = other)))).also { it.check() }
        assertTrue(flow.context.inputLocked)
        flow.submitDraft()
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aOneTimeCodeIsNeverSaved() = runTest {
        val connections = connections(Calls(reported(SecretRouteTrustTier.LOCAL, vault = true)))
        assertTrue(flow(connections).also { it.check() }.canSaveToVault)
        assertFalse(flow(connections.copy(context = connections.context.copy(oneTimeCode = true))).also { it.check() }.canSaveToVault)
    }

    @Test
    fun aHostThatStopsOfferingSealingIsLockedForGood() = runTest {
        flow(connections(Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED)))).check()
        flow(connections(Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, offer = offer("another-request"))))).check()
        assertFalse(trust.hasOfferedSealing("host"))
        flow(connections(Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, offer = offer())))).check()
        assertTrue(trust.hasOfferedSealing("host"))
        for (throughHub in listOf(false, true)) {
            val later = flow(connections(Calls(SecretIntakeResult.Unsupported), throughHub))
            later.check()
            assertEquals(SecretRouteTrustTier.UNVERIFIED, later.context.route.tier)
            later.trustHub()
            assertTrue(later.context.inputLocked)
        }
        assertFalse(memory.values.toString().contains("typed-value"))
    }

    @Test
    fun aDirectAnswerStaysPlainEvenWhenThisPhoneCanSeal() = runTest {
        val sender = Sender()
        // An offer for another request, or none, changes nothing on a direct connection.
        for (offer in listOf(null, offer("another-request"), offer())) {
            val flow = flow(connections(Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, offer = offer)), sender = sender)).also { it.check() }
            assertEquals(SecretRouteTrustTier.DIRECT_ENCRYPTED, flow.context.route.tier)
            flow.submitDraft()
        }
        assertEquals(3, sent.size)
        assertTrue(sender.sealed.isEmpty())
    }

    private suspend fun sealedFlow(sender: Sender, value: String? = "typed-value", vault: Boolean = false) = flow(
        connections(Calls(reported(SecretRouteTrustTier.HUB_FORWARDED_SEALED, vault = vault, offer = offer())), throughHub = true, sender = sender), value = value,
    ).also { it.check() }

    @Test
    fun aSealedAnswerThatWasNotSentKeepsTheEntryAndNeverGoesOutPlain() = runTest {
        val notices = mapOf(
            SealedSendResult.Reason.CANCELLED to SecretFlowNotice.SEAL_CANCELLED, SealedSendResult.Reason.EXPIRED to SecretFlowNotice.SEAL_EXPIRED,
            SealedSendResult.Reason.REFUSED to SecretFlowNotice.SEAL_NOT_SENT, SealedSendResult.Reason.NOT_CONNECTED to SecretFlowNotice.SEAL_NOT_SENT,
        )
        for ((reason, notice) in notices) {
            val sender = Sender(result = SealedSendResult.NotSent(reason))
            val flow = sealedFlow(sender)
            flow.submitDraft()
            assertEquals(notice, flow.notice)
            assertTrue("$reason", flow.draft.hasValue && !flow.busy && !flow.isOver)
            sender.result = SealedSendResult.Sent
            flow.submitDraft()
            assertEquals(SecretSubmission.DELIVERED, flow.draft.submission)
            assertFalse(flow.draft.hasValue)
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aReplacedKeyAsksToPairAgainAndLocksTheInput() = runTest {
        val flow = sealedFlow(Sender(result = SealedSendResult.NotSent(SealedSendResult.Reason.KEY_REPLACED)))
        flow.submitDraft()
        assertEquals(SecretFlowNotice.SEAL_KEY_REPLACED to SealingState.NO_KEY, flow.notice to flow.sealing)
        assertTrue(flow.context.inputLocked && flow.draft.hasValue)
    }

    @Test
    fun anUnclearSealedAnswerIsNeverSentAgain() = runTest {
        val sender = Sender(result = SealedSendResult.Unclear)
        var now = 0L
        val store = PendingComposerSecretsStore({ now }) { _, _ -> }
        val key = SecretRequestKey("env::thr", "req")
        val connections = connections(Calls(reported(SecretRouteTrustTier.LOCAL, offer = offer())), throughHub = true, sender = sender)
        fun open(): SecretAnswerFlow = SecretAnswerFlow(store.draft(key, InboxSecretKind.SECRET).also { store.openRequest(it) { true } }, "Deploy token", connections, send = { reply, _ -> sent += reply })
        val flow = open().also { it.check() }
        flow.draft.fill(SecretRequestDraft.FIELD_SECRET, "typed-value")
        flow.submitDraft()
        assertTrue(flow.isOver && !flow.draft.hasValue)
        // Neither the two-minute rule, nor opening the card again, nor a changed kind makes this request answerable again.
        store.onAppVisible(false)
        now += SECRET_RETENTION_MS
        store.expire()
        store.clearDraft(key)
        val again = open().also { it.check() }
        again.draft.fill(SecretRequestDraft.FIELD_SECRET, "typed-value")
        again.trustHub()
        again.submitDraft()
        assertTrue(again.isOver)
        assertTrue(store.draft(key, InboxSecretKind.LOGIN).submission == SecretSubmission.UNCLEAR)
        assertEquals(1, sender.sealed.size)
        assertTrue(sent.isEmpty())
    }

    /** A hub can write the refusal itself and hold back the offer afterwards. The value must not go to it in plain then. */
    @Test
    fun aRefusalAfterTheEnvelopeLeftEndsTheRequest() = runTest {
        for (reason in listOf(SealedSendResult.Reason.REFUSED, SealedSendResult.Reason.NOT_CONNECTED)) {
            val sender = object : SecretEnvelopeSender {
                override fun state(path: SecretAnswerPath, request: SecretOfferBinding?, offer: SecretIntakeOffer?) = SealingState.READY
                override suspend fun send(
                    path: SecretAnswerPath, request: SecretOfferBinding, offer: SecretIntakeOffer, reply: InboxSecretReply, reason: String, mayLeave: () -> Boolean,
                ): SealedSendResult = if (mayLeave()) SealedSendResult.NotSent(answer) else error("the card is open")
                private val answer = reason
            }
            val flow = flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL, offer = offer())), throughHub = true, sender = sender)).also { it.check() }
            flow.submitDraft()
            // Without a connection nothing went out, so the person can try again.
            val isFinal = reason == SealedSendResult.Reason.REFUSED
            assertEquals("$reason", isFinal, flow.isOver)
            assertEquals("$reason", !isFinal, flow.draft.hasValue)
        }
        assertTrue(sent.isEmpty())
    }

    @Test
    fun aSealedRouteTakesNoReferenceAndNoVaultSave() = runTest {
        val sender = Sender()
        val flow = sealedFlow(sender, vault = true)
        assertTrue(flow.hidesReferences && !flow.canSaveToVault)
        flow.draft.selectProvider("op")
        flow.draft.fill(SecretRequestDraft.FIELD_SECRET, "op://canary/item/field")
        flow.check()
        assertTrue(flow.draft.providerId.isEmpty() && !flow.draft.hasValue)
        val direct = flow(connections(Calls(reported(SecretRouteTrustTier.DIRECT_ENCRYPTED, vault = true)), sender = sender)).also { it.check() }
        assertTrue(!direct.hidesReferences && direct.canSaveToVault)
    }

    @Test
    fun aCardThatGoesAwayDuringThePromptSendsNothing() = runTest {
        val prompt = CompletableDeferred<Unit>()
        var left = false
        val sender = object : SecretEnvelopeSender {
            override fun state(path: SecretAnswerPath, request: SecretOfferBinding?, offer: SecretIntakeOffer?) = SealingState.READY
            override suspend fun send(
                path: SecretAnswerPath, request: SecretOfferBinding, offer: SecretIntakeOffer, reply: InboxSecretReply, reason: String, mayLeave: () -> Boolean,
            ): SealedSendResult {
                prompt.await()
                if (!mayLeave()) return SealedSendResult.NotSent(SealedSendResult.Reason.CANCELLED)
                left = true
                return SealedSendResult.Sent
            }
        }
        fun open() = flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL, offer = offer())), throughHub = true, sender = sender))
        val cancelled = open().also { it.check() }
        val job = launch { cancelled.submitDraft() }
        runCurrent()
        assertEquals(SecretSubmission.SEALING, cancelled.draft.submission)
        job.cancel()
        runCurrent()
        assertTrue(!cancelled.busy && !cancelled.isOver)
        val retired = open().also { it.check() }
        val other = launch { retired.submitDraft() }
        runCurrent()
        retired.retire()
        prompt.complete(Unit)
        other.join()
        assertFalse(left)
        assertTrue(sent.isEmpty() && !retired.isOver)
    }

    @Test
    fun theCardOffersWhatIsMissingForASealedAnswer() = runTest {
        val setup = object : SealingSetupCalls {
            override suspend fun phoneContext(hubEnvironmentId: String) = null
            override suspend fun bind(hubEnvironmentId: String, request: si.goat.mobile.features.library.projects.BindApprovalKeyRequest) = KeyBindAnswer.Unreachable
        }
        suspend fun card(state: SealingState, offered: Boolean = true) = flow(
            connections(Calls(reported(SecretRouteTrustTier.LOCAL, offer = offer())), throughHub = true, sender = Sender(state), checks = Checks(offered))
                .copy(sealingSetup = setup),
        ).also { it.check() }
        assertTrue(card(SealingState.NOT_CONFIRMED).let { it.canCheckMachine && !it.canScanMachine && !it.canSetUpSealing })
        assertTrue(card(SealingState.NOT_CONFIRMED, offered = false).let { !it.canCheckMachine && it.canScanMachine })
        for (state in listOf(SealingState.NO_OFFER, SealingState.NO_KEY)) assertTrue(card(state).let { it.canSetUpSealing && !it.canCheckMachine })
        assertTrue(card(SealingState.HUB_IS_TARGET).let { !it.canSetUpSealing && !it.canCheckMachine && !it.canScanMachine })
        val refused = card(SealingState.OFFER_REFUSED)
        assertEquals(SecretRouteTrustTier.UNVERIFIED, refused.context.route.tier)
        refused.trustHub()
        assertTrue(refused.context.inputLocked && refused.canScanMachine)
    }

    @Test
    fun theVaultSaveComesFirstAndHappensOnce() = runTest {
        val calls = Calls(reported(SecretRouteTrustTier.LOCAL, vault = true))
        val flow = flow(connections(calls))
        assertFalse(flow.canSaveToVault)
        flow.check()
        assertTrue(flow.canSaveToVault)
        flow.draft.saveToVault = true
        flow.submitDraft()
        assertTrue(calls.saves.single().startsWith("DEPLOY_TOKEN|typed-value|https://a.com|sec-"))
        assertEquals(1, sent.size)
        // The answer is refused; the retry must not save again.
        flow.draft.onResponding(true)
        flow.draft.onResponding(false)
        assertEquals(SecretSubmission.NOT_SENT, flow.draft.submission)
        assertTrue(flow.draft.hasValue)
        flow.submitDraft()
        assertEquals(1, calls.saves.size)
        assertEquals(2, sent.size)
    }

    @Test
    fun aRefusedOrUnclearSaveSendsNothingAndKeepsTheValue() = runTest {
        for ((result, notice) in listOf(SecretSaveResult.Refused to SecretFlowNotice.VAULT_REFUSED, SecretSaveResult.Failed to SecretFlowNotice.VAULT_FAILED)) {
            sent.clear()
            val calls = Calls(reported(SecretRouteTrustTier.LOCAL, vault = true)).apply { save = result }
            val flow = flow(connections(calls))
            flow.check()
            flow.draft.saveToVault = true
            flow.submitDraft()
            assertTrue(sent.isEmpty() && flow.draft.hasValue && !flow.draft.saveToVault)
            assertEquals(notice, flow.notice)
            flow.submitDraft()
            assertEquals(1, calls.saves.size)
            assertEquals(1, sent.size)
        }
    }

    @Test
    fun savingIsOfferedForSingleValuesOnly() = runTest {
        for (kind in listOf(InboxSecretKind.LOGIN, InboxSecretKind.CARD)) {
            val flow = flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL, vault = true))), kind, value = null)
            flow.check()
            assertFalse(kind.name, flow.canSaveToVault)
        }
        val quiet = flow(connections(Calls(reported(SecretRouteTrustTier.LOCAL))))
        quiet.check()
        assertFalse(quiet.canSaveToVault)
    }

    @Test
    fun closingTheCardDuringASaveLeavesItUsable() = runTest {
        val never = CompletableDeferred<SecretSaveResult>()
        val calls = object : SecretVaultCalls {
            override suspend fun answer(path: SecretAnswerPath, requestId: String, reply: InboxSecretReply) = CoreActionResult.Accepted
            override suspend fun openIntake(path: SecretAnswerPath, requestId: String) = reported(SecretRouteTrustTier.LOCAL, vault = true)
            override suspend fun saveSecret(path: SecretAnswerPath, name: String, value: String, domain: String?, clientRequestId: String) = never.await()
        }
        val flow = flow(connections(calls))
        flow.check()
        flow.draft.saveToVault = true
        val job = launch { flow.submitDraft() }
        runCurrent()
        assertEquals(SecretSubmission.SAVING_TO_VAULT, flow.draft.submission)
        job.cancel()
        runCurrent()
        assertFalse(flow.busy)
        assertTrue(sent.isEmpty())
    }

    @Test
    fun anIgnoredAnswerIsReportedAsNotSent() {
        val draft = flow(SecretCardConnections()).draft
        draft.answerSent()
        draft.onAwaitTimeout()
        assertEquals(SecretSubmission.NOT_SENT, draft.submission)
        draft.onResponding(true)
        draft.onAwaitTimeout()
        assertEquals(SecretSubmission.RESPONDING, draft.submission)
    }

    @Test
    fun aConfirmedComputerNeedsNoNumberOnADirectConnection() = runTest {
        val checks = Checks()
        val calls = Calls(reported(SecretRouteTrustTier.DIRECT_UNPINNED_SAS))
        val flow = flow(connections(calls, checks = checks))
        flow.check()
        assertTrue(flow.context.inputLocked)
        checks.confirmed = true
        flow.check()
        assertEquals(SecretRouteTrustTier.DIRECT_ENCRYPTED, flow.context.route.tier)
        flow.submitDraft()
        assertEquals(1, sent.size)
        // The same claim through a hub stays locked.
        val hub = flow(connections(calls, throughHub = true, checks = checks)).also { it.check() }
        assertTrue(hub.context.inputLocked)
    }

    @Test
    fun aLoginMayUseASavedItemAndACardMayNot() {
        val saved = InboxSecretReply.Reference("local_vault", "item-1")
        assertTrue(isSecretReplyValid(InboxSecretKind.SECRET, saved))
        assertTrue(isSecretReplyValid(InboxSecretKind.LOGIN, saved))
        assertFalse(isSecretReplyValid(InboxSecretKind.CARD, saved))
        assertFalse(isSecretReplyValid(InboxSecretKind.LOGIN, InboxSecretReply.Reference("", "item-1")))
    }

    @Test
    fun vaultNamesComeFromTheLabelButNeverFromTheKey() {
        assertEquals("DEPLOY_TOKEN", vaultSecretName("Deploy token!", "value"))
        assertEquals("_2FA_KEY", vaultSecretName("2FA key", "value"))
        assertEquals("SECRET", vaultSecretName("배포 토큰", "value"))
        assertEquals("SECRET", vaultSecretName("HUNTER2X", "HUNTER2X"))
        assertNotEquals("", vaultSecretName("", ""))
        assertNull(vaultSecretName("a".repeat(200), "v").takeIf { it.length > 64 })
    }
}
