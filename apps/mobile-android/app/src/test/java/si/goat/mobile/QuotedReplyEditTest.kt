package si.goat.mobile

import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.detail.ThreadBranchController
import si.goat.mobile.features.threads.detail.ThreadBranchRequests

/** Edit of an earlier message: only the words change, and the computer learns which message it was. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.quotededit"])
class QuotedReplyEditTest : Beta23BranchingHarness() {
    private val quoted = ""","quotedMessage":{"excerpt":"Found it.","messageId":"i-r1"}"""
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    @Before
    fun rules() {
        QuotedReplies.testCore = QuotedReplyCoreStandIn()
        ThreadBranchRequests.forgetForTests(andSaved = true)
        ThreadBranchRequests.attach(RuntimeEnvironment.getApplication())
    }

    @After
    fun noRules() {
        QuotedReplies.testCore = null
        ThreadBranchRequests.forgetForTests(andSaved = true)
        scope.cancel()
    }

    private fun client(message: String) = BranchClient(
        load(listOf("""{"seq":1,"type":"thread.created"}""", accepted(2, "m1", "Build it"), started(3, "r1", "m1"), answered(4, "r1"), finished(5, "r1"), message, started(7, "r2", "m2"), answered(8, "r2"), finished(9, "r2"))),
    ).also { it.answer = { _, _ -> CoreValueResult.Success("{}") } }

    private fun BranchClient.controls(readsInput: Boolean) = ThreadBranchController(
        coreClient = this, threadKey = key, scope = scope, drafts = drafts, canOperate = MutableStateFlow(true),
        onFeedback = { feedback += it }, text = { RuntimeEnvironment.getApplication().getString(it) }, readsEditedInput = { readsInput },
    ).also { settle(); hostStatus(env, branching) }

    private fun BranchClient.edit(readsInput: Boolean, change: (String) -> String = { it }): ThreadBranchController = controls(readsInput).also { controls ->
        controls.beginEdit("m2", change(thread.value!!.items.first { it.id == "m2" }.body)); settle()
        controls.sendEdit(); settle()
    }

    @Test
    fun theComputerLearnsWhichMessageWasEdited() {
        val client = client(accepted(6, "m2", "Use Java", extra = quoted))
        val controls = client.controls(readsInput = true)
        controls.beginEdit("m2", "Use Kotlin"); settle()
        assertEquals("The quote shows while the words change", "Found it.", controls.edit?.quote?.excerpt)
        controls.sendEdit(); settle()
        val sent = client.params("rewind_branch").single()
        assertEquals("m2", sent.getString("editedInputId"))
        assertEquals("The computer copies the quote itself", "Use Kotlin", sent.getString("newText"))
        assertEquals("r2", sent.getString("targetRunId"))
        assertNull("It went out, so the sheet closes", controls.edit)
    }

    @Test
    fun anOlderComputerIsNotToldTheId() {
        val client = client(accepted(6, "m2", "Use Java"))
        client.edit(readsInput = false) { "Use Kotlin" }
        assertEquals(listOf<Pair<String, String?>>("r2" to "Use Kotlin"), client.rewinds)
        assertTrue(client.params("rewind_branch").isEmpty())
    }

    @Test
    fun anOldQuoteGoesBackAboveTheWords() {
        val old = QuotedReplyCoreStandIn.cases("legacy").first { it.getString("name") == "the owner's case" }
        val line = JSONObject(accepted(6, "m2")).put("text", old.getString("text")).toString()
        val client = client(line)
        client.edit(readsInput = false) { body ->
            assertEquals("Only the words are edited", old.getJSONObject("expect").getString("body"), body)
            assertFalse(body.startsWith(">"))
            body
        }
        assertEquals(old.getString("text"), client.rewinds.single().second)
    }

    @Test
    fun aForkStartsWithTheMessageAndItsQuote() {
        val client = client(accepted(6, "m2", "Use Java", extra = quoted))
        val controls = client.controls(readsInput = true).also { it.onOpenThread = {} }
        controls.fork(client.thread.value!!.items.first { it.id == "m2" }); settle()
        assertEquals("Use Java" to "Found it.", drafts.get("$env::forked").let { it.draftText to it.quote?.excerpt })
    }
}
