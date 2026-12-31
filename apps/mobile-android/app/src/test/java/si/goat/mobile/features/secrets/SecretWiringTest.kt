package si.goat.mobile.features.secrets

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.machineKeys
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.settings.secretproviders.OnePasswordAccount
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ThreadDraftHandOver
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.preview.PreviewGoatCoreClient

/** The places where the rest of the app hands something to the secret package, or gets something from it. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SecretWiringTest {
    private val key = "sk-" + "a1B2".repeat(10)
    private var now = 0L
    private val store = PendingComposerSecretsStore({ now }) { _, _ -> }

    @After
    fun tearDown() {
        SecretRequestFactsStore.clearForTests()
        SecretIntakeHosts.clearForTests()
    }

    private fun opened(requestId: String, secret: String) =
        """{"type":"request.opened","seq":4,"requestId":"$requestId","kind":"secret","summary":"Log in","secret":$secret}"""

    private fun inboxItem(requestId: String) = InboxQueueItem(
        id = requestId, kind = InboxQueueKind.SECRET, machineId = "env", machineLabel = "Mac", threadTitle = "T", title = "Log in", environmentId = "env", requestId = requestId, threadId = "thr",
    )

    @Test
    fun theThreadLogTellsTheCardWhatTheInboxDoesNot() {
        assertEquals(InboxSecretKind.SECRET, ThreadRequestWireParser.fromInboxSecret(inboxItem("r1"))!!.kind)
        LiveGoatCoreClientFeedParser.parseLogLine(
            JSONObject(opened("r1", """{"kind":"login","label":"GitHub","reason":"x","placeholder":"you@x.com","siteOrigin":"https://github.com/login","vaultChoices":[{"id":"v1","name":"Work"}]}""")),
            0,
        )
        val request = ThreadRequestWireParser.fromInboxSecret(inboxItem("r1"))!!
        assertEquals(InboxSecretKind.LOGIN, request.kind)
        assertEquals("you@x.com", request.placeholder)
        val context = SecretRequestFactsStore.of("r1")!!.context
        assertEquals("https://github.com", context.canonicalOrigin)
        assertEquals(listOf("v1"), context.choices.map { it.id })
        assertFalse(context.inputLocked)
    }

    @Test
    fun twoDifferentAddressesLockTheInput() {
        fun context(origin: String, siteOrigin: String) =
            parseSecretVaultContext(JSONObject().put("origin", origin).put("siteOrigin", siteOrigin))
        assertTrue(context("https://a.com", "https://b.com").let { it.inputLocked && it.canonicalOrigin == null })
        assertTrue(context("https://a.com", "https://a.com@b.com").inputLocked)
        assertEquals("https://a.com", context("https://a.com/x", "https://A.com:443").canonicalOrigin)
    }

    @Test
    fun savedItemsAreHiddenWhileTheSandboxIsOff() {
        val request = JSONObject("""{"vaultChoices":[{"id":"v1","name":"Work"}],"vaultSkip":"sandbox_bypass"}""")
        assertTrue(parseSecretVaultContext(request).choices.isEmpty())
        assertEquals(1, parseSecretVaultContext(request.put("vaultSkip", "account_choice")).choices.size)
        val reason = SecretVaultSkipReason.SANDBOX_BYPASS
        assertEquals("Saved Vault items are unavailable while sandbox protection is off. One-time entry only.", SecretVaultStrings.of(java.util.Locale.ENGLISH).skip(reason, null))
        assertEquals("샌드박스 보호가 꺼져 있어 저장 항목을 사용할 수 없어요. 1회 입력만 가능해요.", SecretVaultStrings.of(java.util.Locale.KOREAN).skip(reason, null))
    }

    @Test
    fun onlyTheNewestRequestsAreKept() {
        repeat(SecretRequestFactsStore.MAX_REQUESTS + 3) { SecretRequestFactsStore.remember("r$it", JSONObject().put("kind", "secret")) }
        assertEquals(SecretRequestFactsStore.MAX_REQUESTS, SecretRequestFactsStore.facts.value.size)
        assertNull(SecretRequestFactsStore.of("r2"))
        val image = JSONObject().put("kind", "secret").put("previewImageDataUrl", "data:image/png;base64,AA==")
        repeat(SecretRequestFactsStore.MAX_PREVIEWS + 2) { SecretRequestFactsStore.remember("p$it", image) }
        assertEquals(SecretRequestFactsStore.MAX_PREVIEWS, SecretRequestFactsStore.facts.value.values.count { it.context.previewImageDataUrl != null })
    }

    @Test
    fun aSecondDescriptionOfTheSameRequestLocksIt() {
        val first = JSONObject("""{"kind":"login","siteOrigin":"https://a.com","vaultChoices":[{"id":"v1","name":"Work"}]}""")
        SecretRequestFactsStore.remember("r1", first)
        SecretRequestFactsStore.remember("r1", first)
        assertFalse(SecretRequestFactsStore.of("r1")!!.context.inputLocked)
        SecretRequestFactsStore.remember("r1", JSONObject("""{"kind":"login","siteOrigin":"https://evil.com"}"""))
        SecretRequestFactsStore.remember("r1", first)
        val facts = SecretRequestFactsStore.of("r1")!!
        assertEquals(InboxSecretKind.LOGIN, facts.kind)
        assertTrue(facts.context.inputLocked && facts.context.choices.isEmpty())
    }

    @Test
    fun ordinaryTextThatNamesAFileStaysAsItIs() {
        for (text in listOf("my notes (saved in `docs/plan.md`)", "KEY (saved in `/tmp/secrets.txt`)")) {
            assertEquals(ComposerSecretReferences.Stripped(text, emptyList()), ComposerSecretReferences.strip(text))
        }
        for (path in listOf("/home/me/.goat2/secrets/files/0123", "/home/me/.goat2/secret-files/thr/0123")) {
            assertEquals(listOf("KEY"), ComposerSecretReferences.strip("Use KEY (saved in `$path`)").names)
        }
        assertEquals("Use KEY now", ComposerSecretReferences.readable("Use [secret:KEY] now"))
    }

    @Test
    fun whatIsTypedIntoTheAddSheetIsClearedToo() {
        store.newSecret("env::thr").apply { name.edit { append("API_KEY") }; value.edit { append("typed") } }
        store.holdThread("env::thr")
        store.onAppVisible(false)
        now += SECRET_RETENTION_MS
        assertEquals("", store.newSecret("env::thr").value.text.toString())
    }

    @Test
    fun aClearedKeyIsReportedOnce() {
        store.add("env::thr", "SENT", key)
        store.markSent("env::thr", listOf("SENT"))
        store.add("env::thr", "API_KEY", "waiting")
        store.holdThread("env::thr").close()
        now += SECRET_RETENTION_MS
        assertEquals(listOf("API_KEY"), store.takeExpiredNames("env::thr"))
        assertTrue(store.takeExpiredNames("env::thr").isEmpty())
    }

    @Test
    fun aRequestThatChangesItsKindSaysSo() {
        val request = SecretRequestKey("env::thr", "req")
        store.draft(request, InboxSecretKind.SECRET).fill(SecretRequestDraft.FIELD_SECRET, "typed")
        assertTrue(store.draft(request, InboxSecretKind.LOGIN).startedOver)
        assertFalse(store.draft(SecretRequestKey("env::thr", "other"), InboxSecretKind.LOGIN).startedOver)
    }

    @Test
    fun anOpenRequestIsFoundAgainHoweverSlowlyTheThreadFollows() = runTest {
        val open = listOf("new", "mine", "older").map { SecretRequestKey("env::thr", it) }
        for (delayMs in listOf(0L, 70L, 150L, 600L)) {
            // The stored position can be past the end after the list became shorter.
            for (start in listOf(0, 1, 2, 7)) {
                var stored = start
                fun shown() = stored.coerceIn(0, open.lastIndex).let { ShownSecretRequest(it, open[it]) }
                val flow = MutableStateFlow(shown())
                returnToRequest(open[1], open.size, flow) { offset ->
                    stored = (stored + offset).coerceAtLeast(0)
                    val next = shown()
                    launch { delay(delayMs); flow.value = next }
                }
                assertEquals("after $delayMs ms from $start", open[1], flow.value.key)
                var steps = 0
                returnToRequest(SecretRequestKey("env::thr", "gone"), open.size, flow) { offset ->
                    steps++
                    stored = (stored + offset).coerceAtLeast(0)
                    val next = shown()
                    launch { delay(delayMs); flow.value = next }
                }
                assertEquals(open.size, steps)
            }
        }
    }

    @Test
    fun aKeyPastedIntoAnEditedMessageBecomesOneOfItsNames() {
        val threadKey = secretThreadKey("env", "edit")
        val shared = PendingComposerSecretsStore.shared
        val hidden = shared.draft(SecretRequestKey(threadKey, "req"), InboxSecretKind.SECRET)
        val card = shared.openRequest(hidden) { true }
        try {
            val before = TextFieldValue("Use ", TextRange(4))
            val (draft, names) = takeKeysIntoEdit("env::edit", before, TextFieldValue("Use $key", TextRange(4 + key.length)), listOf("OLD"))
            assertEquals("Use ", draft.text)
            assertEquals("OLD", names.first())
            assertEquals(2, names.size)
            assertFalse(hidden.hasValue)
            assertTrue("the next message would carry it too", shared.unsentNames(threadKey).isEmpty())
            assertFalse(key in ComposerSecretReferences.outgoingText(draft.text, names))
            assertEquals(before to listOf("OLD"), takeKeysIntoEdit("env::edit", before, before, listOf("OLD")))
        } finally {
            card.close()
            shared.clearThread(threadKey)
        }
    }

    @Test
    fun anEntryThatTimedOutSaysSo() {
        val draft = store.draft(SecretRequestKey("env::thr", "req"), InboxSecretKind.SECRET)
        store.openRequest(draft) { true }
        store.onAppVisible(false)
        now += SECRET_RETENTION_MS
        store.expire()
        assertFalse(draft.timedOut)
        draft.fill(SecretRequestDraft.FIELD_SECRET, "typed")
        store.expire()
        assertTrue(draft.timedOut && !draft.hasValue)
    }

    @Test
    fun theAnsweringComputerComesFromThePairingRecords() {
        fun host(env: String, node: String, label: String) =
            PersistedPairedHost(env, label, node, "noise", "phone", emptyList(), emptyList(), ConnectionRouteKind.PEN_RELAY)
        val paired = listOf(host("env-mini", "node-mini", "Mini"), host("env-studio", "node-studio", "Studio"))
        fun machine(id: String) = JSONObject().put("nodeId", id).put("name", "Told by the hub").put("penNodeId", "node-told")
        assertEquals(SecretAnswerPath(null, SecretPairedHost("node-mini", "Mini"), "env-mini"), secretAnswerPath("env-mini", null, paired))
        val hub = SecretHub("env-mini", "Mini")
        val studio = secretAnswerPath("env-mini", machine("env-studio"), paired)
        assertEquals(hub to SecretPairedHost("node-studio", "Studio"), studio.hub to studio.target)
        assertEquals("env-mini" to "env-studio", studio.transport to JSONObject(studio.machine!!).getString("nodeId"))
        assertEquals(SealingRoute(paired[1].machineKeys, paired[0].machineKeys, "phone"), studio.sealing)
        // A name may be found by node id. A sealed answer needs the record with exactly the environment id.
        val alias = secretAnswerPath("env-mini", machine("node-studio"), paired)
        assertEquals("Studio" to null, alias.target?.name to alias.sealing?.target)
        assertNull(secretAnswerPath("node-mini", machine("env-studio"), paired).sealing)
        assertEquals(hub to null, secretAnswerPath("env-mini", machine("env-unpaired"), paired).let { it.hub to it.target })
        assertEquals(SecretAnswerPath(transport = "env-unpaired"), secretAnswerPath("env-unpaired", null, paired))
    }

    @Test
    fun koreanParticlesFollowTheName() {
        val korean = SecretVaultStrings.of(java.util.Locale.KOREAN)
        fun title(machine: String?) = korean.routeTitle(SecretRouteTrust(SecretRouteTrustTier.DIRECT_ENCRYPTED, targetMachine = machine))
        assertEquals("회사 맥과 암호화해 직접 연결됨", title("회사 맥"))
        assertEquals("대상 컴퓨터와 암호화해 직접 연결됨", title(null))
        assertEquals("Studio과(와) 암호화해 직접 연결됨", title("Studio"))
    }

    @Test
    fun onlyTheHostItselfCanSayThatItTakesPart() = runTest {
        SecretIntakeHosts.attach()
        val status = JSONObject().put("type", "host_status").put("secretIntake", true)
        HostLiveFeatureFrameBus.dispatch("hub", JSONObject(status.toString()).put("machine", JSONObject().put("nodeId", "other")))
        assertNull(SecretIntakeHosts.advertises(null, "hub"))
        HostLiveFeatureFrameBus.dispatch("hub", status)
        assertEquals(true, SecretIntakeHosts.advertises(null, "hub"))
        assertFalse(SecretIntakeHosts.hasSaid("hub", HostSecretFeature.MACHINE_CHECK))
        HostLiveFeatureFrameBus.dispatch("hub", JSONObject().put("type", "host_status").put("machineCheck", true).put("secretProviders", true))
        assertEquals(false, SecretIntakeHosts.advertises(null, "hub"))
        assertTrue(SecretIntakeHosts.hasSaid("hub", HostSecretFeature.MACHINE_CHECK) && SecretIntakeHosts.hasSaid("hub", HostSecretFeature.PROVIDERS))
    }

    private fun paste(before: String, selection: TextRange, inserted: String): TextFieldValue? {
        val text = before.replaceRange(selection.min, selection.max, inserted)
        return withoutPastedKeys(TextFieldValue(before, selection), TextFieldValue(text, TextRange(selection.min + inserted.length))) {
            store.routePaste("env::thr", it)
        }
    }

    @Test
    fun aPastedKeyNeverReachesTheMessage() {
        assertEquals(TextFieldValue("", TextRange(0)), paste("", TextRange(0), key))
        assertEquals(listOf(key), store.chips("env::thr").value.map { store.value("env::thr", it.id) })
        // The text before the cursor starts like the key, and a selection is replaced.
        assertEquals("sk-|now", paste("sk-now", TextRange(3), key)!!.let { it.text.substring(0, it.selection.end) + "|" + it.text.substring(it.selection.end) })
        assertEquals("use  here", paste("use this here", TextRange(4, 8), key)!!.text)
        assertEquals("Deploy with now", paste("", TextRange(0), "Deploy with $key now")!!.text)
    }

    @Test
    fun aKeyIsFoundHoweverTheKeyboardPutsItIn() {
        fun change(before: String, after: String) =
            withoutPastedKeys(TextFieldValue(before, TextRange(before.length)), TextFieldValue(after, TextRange(after.length))) { store.routePaste("env::thr", it) }!!.text
        assertEquals("use ", change("use token", "use $key"))
        assertEquals("use ", change("use sk", "use $key"))
        assertEquals("", change("hello", key))
        assertEquals("Deploy with now please", change("", "Deploy with $key now please"))
        // A key the person kept as text stays, and a second one is still taken out.
        val other = "sk-" + "Z9y8".repeat(10)
        assertEquals("$key ", change("$key ", "$key $other"))
    }

    @Test
    fun ordinaryTypingAndTextAreLeftAlone() {
        assertNull(paste("hello", TextRange(5), " and a longer sentence without any key"))
        assertNull(withoutPastedKeys(TextFieldValue(key.dropLast(1), TextRange(key.length - 1)), TextFieldValue(key, TextRange(key.length))) { throw AssertionError("scanned a keystroke") })
        assertNull(withoutPastedKeys(TextFieldValue("abc", TextRange(3)), TextFieldValue("abcd", TextRange(4))) { throw AssertionError("scanned a keystroke") })
        // Backspace after a key that the person chose to keep as text.
        assertNull(withoutPastedKeys(TextFieldValue(key + "x", TextRange(key.length + 1)), TextFieldValue(key, TextRange(key.length))) { throw AssertionError("scanned a deletion") })
    }

    @Test
    fun aPasteKeepsItsOtherWordsWhenTheKeyFillsARequest() {
        val draft = store.draft(SecretRequestKey("env::thr", "req"), InboxSecretKind.SECRET)
        store.openRequest(draft) { true }
        assertEquals("the token is", paste("", TextRange(0), "the token is $key")!!.text.trim())
        assertEquals(key, draft.field(SecretRequestDraft.FIELD_SECRET).text.toString())
        assertFalse(store.routePaste("env::thr", "x").toString().contains(key))
    }

    @Test
    fun aSentKeyLeavesTheComposerAndCanStillAnswer() {
        val chip = store.add("env::thr", "API_KEY", key)!!
        store.markSent("env::thr", store.unsentNames("env::thr"))
        assertTrue(store.unsentNames("env::thr").isEmpty())
        assertEquals(key, store.value("env::thr", chip.id))
        // The same name can be used again, and then it means the new value.
        val second = store.add("env::thr", "API_KEY", "second-value")!!
        assertEquals("second-value", store.value("env::thr", second.id))
        assertEquals(1, store.chips("env::thr").value.size)
        assertEquals(listOf("API_KEY"), store.unsentNames("env::thr"))
    }

    @Test
    fun aMessageThatComesBackTurnsItsMarkerIntoAChip() {
        val secrets = ThreadComposerSecrets("env::thr", store)
        store.add("env::thr", "API_KEY", key)
        store.markSent("env::thr", listOf("API_KEY"))
        assertNull(secrets.takeMarkupOut("Deploy it"))
        assertEquals(ThreadComposerSecrets.Restored("Deploy", listOf("GONE")), secrets.takeMarkupOut("Deploy [secret:API_KEY] [secret:GONE]"))
        assertEquals(listOf("API_KEY"), store.unsentNames("env::thr"))
    }

    @Test
    fun theSlashCommandOpensTheSheetInsteadOfBeingSent() {
        val secrets = ThreadComposerSecrets("env::thr", store)
        var cleared = false
        assertFalse(secrets.opensFor("/secret please") { cleared = true })
        assertTrue(secrets.opensFor(" /secret ") { cleared = true })
        assertTrue(cleared && secrets.sheetOpen)
    }

    @Test
    fun onePasswordSourcesComeFromTheAccountsOfTheComputer() {
        val accounts = listOf(OnePasswordAccount("op", "Team", "team.1password.com"), OnePasswordAccount("home", account = "my.1password.com"))
        assertEquals(listOf("op" to "Team", "home" to "home"), onePasswordProviders(accounts).map { it.id to it.label })
        assertTrue(onePasswordProviders(emptyList()).isEmpty())
    }

    @Test
    fun aMessageCarriesOnlyTheNameAndKeepsTheKeyUntilItIsAccepted() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val texts = mutableListOf<String>()
        var result: CoreActionResult = CoreActionResult.Rejected("no")
        val client = object : GoatCoreClient by base {
            override suspend fun sendMessageWithOptions(
                threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
            ): CoreActionResult = result.also { texts += text }
        }
        val environmentId = base.workspace.value.threads.first { it.id == "thread-m3b" }.environmentId
        val threadKey = secretThreadKey(environmentId, "thread-m3b")
        val shared = PendingComposerSecretsStore.shared
        try {
            shared.add(threadKey, "API_KEY", key)
            val viewModel = ThreadViewModel(threadId = "thread-m3b", coreClient = client, scope = backgroundScope)

            viewModel.updateDraftText("Deploy it")
            viewModel.sendMessage()
            assertEquals("Deploy it", viewModel.uiState.value.draftText)
            assertEquals(listOf("API_KEY"), shared.unsentNames(threadKey))

            result = CoreActionResult.Accepted
            viewModel.sendMessage()
            assertEquals(listOf("Deploy it [secret:API_KEY]", "Deploy it [secret:API_KEY]"), texts)
            assertTrue(shared.unsentNames(threadKey).isEmpty())

            shared.add(threadKey, "ONLY", "value-of-only")
            assertFalse(viewModel.uiState.value.canSend)
            assertTrue(viewModel.uiState.value.copy(hasSecrets = true).canSend)
            viewModel.sendMessage()
            assertEquals("[secret:ONLY]", texts.last())

            viewModel.updateDraftText("Next")
            viewModel.sendMessage()
            assertEquals("Next", texts.last())
            assertFalse(texts.any { key in it })
        } finally {
            shared.clearThread(threadKey)
        }
    }

    /** The composer is free again while the files of a message go up, long before its send ends. */
    @Test
    fun theNextMessageDoesNotNameTheKeysOfOneThatIsStillUploading() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val texts = mutableListOf<String>()
        val uploaded = CompletableDeferred<Unit>()
        val client = object : GoatCoreClient by base {
            override suspend fun sendMessageWithOptions(
                threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                texts += text
                if (texts.size == 1) {
                    currentCoroutineContext()[ThreadDraftHandOver]!!.onOutboxAccepted(releasesComposer = true)
                    uploaded.await()
                }
                return CoreActionResult.Accepted
            }
        }
        val threadKey = secretThreadKey(base.workspace.value.threads.first { it.id == "thread-m3b" }.environmentId, "thread-m3b")
        val shared = PendingComposerSecretsStore.shared
        try {
            shared.add(threadKey, "API_KEY", key)
            val viewModel = ThreadViewModel(threadId = "thread-m3b", coreClient = client, scope = backgroundScope)
            viewModel.updateDraftText("With a photo")
            viewModel.sendMessage()
            assertEquals("", viewModel.uiState.value.draftText)
            assertTrue(shared.unsentNames(threadKey).isEmpty())
            shared.add(threadKey, "OTHER_KEY", "value-of-the-other")
            viewModel.updateDraftText("The next one")
            viewModel.sendMessage()
            assertEquals(listOf("With a photo [secret:API_KEY]", "The next one [secret:OTHER_KEY]"), texts)
            uploaded.complete(Unit)
            assertTrue(shared.unsentNames(threadKey).isEmpty())
        } finally {
            shared.clearThread(threadKey)
        }
    }

    /** The message is in the outbox when the screen goes away before the answer. */
    @Test
    fun aCancelledSendThatIsAlreadySavedTakesItsKeysAlong() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override suspend fun sendMessageWithOptions(
                threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
            ): CoreActionResult {
                currentCoroutineContext()[ThreadDraftHandOver]!!.onOutboxAccepted()
                awaitCancellation()
            }
        }
        val threadKey = secretThreadKey(base.workspace.value.threads.first { it.id == "thread-m3b" }.environmentId, "thread-m3b")
        val shared = PendingComposerSecretsStore.shared
        val screen = CoroutineScope(UnconfinedTestDispatcher(testScheduler) + Job())
        try {
            shared.add(threadKey, "API_KEY", key)
            val viewModel = ThreadViewModel(threadId = "thread-m3b", coreClient = client, scope = screen)
            viewModel.updateDraftText("Deploy it")
            viewModel.sendMessage()
            assertEquals(listOf("API_KEY"), shared.unsentNames(threadKey))
            screen.cancel()
            assertTrue(shared.unsentNames(threadKey).isEmpty())
        } finally {
            shared.clearThread(threadKey)
        }
    }

    @Test
    fun aOnePasswordChipIsSentAsItsReference() {
        val store = PendingComposerSecretsStore.shared
        store.add("env::op", "API_KEY", key)
        store.add("env::op", "DB_PASSWORD", "op://Work/db/password", providerId = "work")
        assertEquals("Deploy [secret:API_KEY] op://Work/db/password", ComposerSecretMessage.forThread("env" to "op").outgoing("Deploy"))
        store.clearThread("env::op")
    }

    @Test
    fun commandsAreSentWordForWord() {
        PendingComposerSecretsStore.shared.add("env::cmd", "API_KEY", key)
        val message = ComposerSecretMessage.forThread("env" to "cmd")
        assertEquals("/compact", message.outgoing("/compact"))
        message.accepted("/compact")
        assertEquals(listOf("API_KEY"), PendingComposerSecretsStore.shared.unsentNames("env::cmd"))
        PendingComposerSecretsStore.shared.clearThread("env::cmd")
    }
}
