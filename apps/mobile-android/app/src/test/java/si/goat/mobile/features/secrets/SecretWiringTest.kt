package si.goat.mobile.features.secrets

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlinx.coroutines.ExperimentalCoroutinesApi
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
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.preview.PreviewGoatCoreClient

/** The places where the rest of the app hands something to the secret package, or gets something from it. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SecretWiringTest {
    private val key = "sk-" + "a1B2".repeat(10)
    private val store = PendingComposerSecretsStore({ 0L }) { _, _ -> }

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
    }

    @Test
    fun onlyTheHostItselfCanSayThatItTakesPart() = runTest {
        SecretIntakeHosts.attach()
        val status = JSONObject().put("type", "host_status").put("secretIntake", true)
        HostLiveFeatureFrameBus.dispatch("hub", JSONObject(status.toString()).put("machine", JSONObject().put("nodeId", "other")))
        assertNull(SecretIntakeHosts.advertises(null, "hub"))
        HostLiveFeatureFrameBus.dispatch("hub", status)
        assertEquals(true, SecretIntakeHosts.advertises(null, "hub"))
        HostLiveFeatureFrameBus.dispatch("hub", JSONObject().put("type", "host_status"))
        assertEquals(false, SecretIntakeHosts.advertises(null, "hub"))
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
    fun ordinaryTypingAndTextAreLeftAlone() {
        assertNull(paste("hello", TextRange(5), " and a longer sentence without any key"))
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
    fun onePasswordSourcesComeFromTheHostSettings() {
        val settings = JSONObject("""{"secretProviders":{"op":{"kind":"one_password","label":"Team"},"x":{"kind":"other"},"bad":3}}""")
        assertEquals(listOf("op" to "Team"), onePasswordProviders(settings).map { it.id to it.label })
        assertTrue(onePasswordProviders(null).isEmpty())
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

            viewModel.updateDraftText("Next")
            viewModel.sendMessage()
            assertEquals("Next", texts.last())
            assertFalse(texts.any { key in it })
        } finally {
            shared.clearThread(threadKey)
        }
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
