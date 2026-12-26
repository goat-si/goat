package si.goat.mobile

import android.app.RemoteInput
import android.content.Intent
import android.os.Bundle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.push.NotificationReplyActionReceiver
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore

/** Words typed into a notification while its thread is not open. The notification says that it is a question, and the Inbox often knows which one. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class NotificationQuestionReplyTest {
    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ThreadLogFactsStore.clearAllForTests()
    }

    @After
    fun tearDown() {
        NotificationReplyActionReceiver.clearTestOverrides()
        Dispatchers.resetMain()
    }

    private fun TestScope.reply(text: String, kind: String = "question", list: Beta26Computer.() -> Unit = {}): List<JSONObject> {
        val pc = Beta26Computer.start(this).apply(list)
        val context = RuntimeEnvironment.getApplication()
        NotificationReplyActionReceiver.clientOverrideForTests = { pc.client }
        val intent = Intent(NotificationReplyActionReceiver.ACTION_DIRECT_REPLY).setPackage(context.packageName)
            .putExtra(NotificationReplyActionReceiver.EXTRA_ENVIRONMENT_ID, Beta26Computer.ENV).putExtra(NotificationReplyActionReceiver.EXTRA_THREAD_ID, "thr-w")
            .putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_ID, "ask-1").putExtra(NotificationReplyActionReceiver.EXTRA_REQUEST_KIND, kind)
            .putExtra(NotificationReplyActionReceiver.EXTRA_ALERT_KIND, "needs_you")
        val words = Bundle().apply { putCharSequence(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT, text) }
        RemoteInput.addResultsToIntent(arrayOf(RemoteInput.Builder(NotificationReplyActionReceiver.KEY_DIRECT_REPLY_TEXT).build()), intent, words)
        NotificationReplyActionReceiver().onReceive(context, intent)
        if (kind == "question") pc.await("the answer") { pc.sent("resolve_request").isNotEmpty() }
        return pc.sent("resolve_request")
    }

    /** A question that is only a summary needs both: the words, and "answers" for an older computer between them (ui_control.rs). */
    @Test
    fun aQuestionThatNothingHereKnowsGetsBothFields() = runTest {
        val sent = reply("Canary").single()
        assertEquals("answered", sent.getString("outcome"))
        assertEquals("Canary", sent.optString("text"))
        assertEquals("""{"ask-1":"Canary"}""", sent.optJSONObject("answers")?.toString())
    }

    /** An engine reads an answer only under the id of its question. */
    @Test
    fun aQuestionOfTheInboxIsAnsweredUnderItsOwnId() = runTest {
        val options = JSONArray(listOf("Beta" to "b", "Production" to "prod").map { (label, value) -> JSONObject().put("label", label).put("value", value) })
        val question = JSONObject().put("id", "track").put("header", "").put("question", "Which track?").put("options", options)
        val listed: Beta26Computer.() -> Unit = {
            inbox(
                JSONObject().put("id", "pending:thr-w:ask-1").put("kind", "question").put("source", "pending_request").put("title", "Which track?").put("context", "")
                    .put("from", JSONObject().put("threadId", "thr-w").put("threadTitle", "Builder")).put("status", "open").put("options", JSONArray())
                    .put("createdAt", Beta26Computer.AT).put("updatedAt", Beta26Computer.AT).put("dock", JSONObject().put("threadId", "thr-w").put("requestId", "ask-1"))
                    .put("pending", JSONObject().put("threadId", "thr-w").put("requestId", "ask-1").put("questions", JSONArray().put(question))),
            )
        }
        val typed = reply("Canary", list = listed).single()
        assertEquals("""{"track":"Canary"}""", typed.optJSONObject("answers")?.toString())
        assertFalse("$typed", typed.has("text"))
        assertEquals("""{"track":"prod"}""", reply("production", list = listed).single().optJSONObject("answers")?.toString())
    }

    /** The computer refuses "answers" on a decision, so it is answered in the app. */
    @Test
    fun aDecisionIsNotAnsweredFromANotification() = runTest {
        assertEquals(emptyList<JSONObject>(), reply("Ship it", kind = "decision"))
    }
}
