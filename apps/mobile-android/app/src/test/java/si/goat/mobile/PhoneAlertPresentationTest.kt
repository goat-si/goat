package si.goat.mobile

import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.res.Configuration
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.push.PhoneAlertAction
import si.goat.mobile.core.push.PhoneAlertBurst
import si.goat.mobile.core.push.PhoneAlertFacts
import si.goat.mobile.core.push.PhoneAlertGroups
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.PhoneAlertPresentation

/** The rules both phones share (phone_alert_content_v1.json), on the notifications this app posts. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = android.app.Application::class)
class PhoneAlertPresentationTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val manager = context.getSystemService(NotificationManager::class.java)!!
    private val golden = run {
        val path = "crates/goat2-contracts/tests/fixtures/phone_alert_content_v1.json"
        JSONObject(generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, path) }.first(File::isFile).readText())
    }

    private fun JSONArray.objects() = (0 until length()).map(::getJSONObject)
    private fun inLanguage(tag: String): Context =
        context.createConfigurationContext(Configuration(context.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) })

    private fun Notification.text(key: String) = extras.getCharSequence(key)?.toString()

    /** applicationContext would bring the test's own language back. */
    private fun poster(on: Context = context, localTitle: String? = null) = PhoneAlertPoster(on, foreground = { false }) { _, _ -> localTitle }

    private fun post(event: String, kind: String = "bot_reply", thread: String = "t1", bot: String? = "main", request: String? = null, body: String = "Hi") {
        val frame = JSONObject().put("type", "phone_alert").put("viaPush", false).put("eventId", event).put("kind", kind).put("threadId", thread)
            .put("botId", bot).put("requestId", request).put("title", "Alfred").put("preview", body)
        poster().onFrame("env", frame.toString(), NotificationPrivacyMode.FULL)
    }

    @Test fun theCatalogsHoldTheSharedWords() {
        val words = golden.getJSONObject("words")
        for (key in words.keys()) for (language in words.getJSONObject(key).keys()) {
            val id = context.resources.getIdentifier("phone_alert_$key", "string", "si.goat.mobile").takeIf { it != 0 }
                ?: R.string::class.java.getField("phone_alert_$key").getInt(null)
            assertEquals("$key $language", words.getJSONObject(key).getString(language), inLanguage(language).getString(id))
        }
    }

    @Test fun everyAlertLooksAsAgreed() {
        val cases = golden.getJSONArray("alerts").objects()
        assertTrue(cases.size > 20)
        for (item in cases) for ((privacy, shown, actions) in listOf(
            Triple(NotificationPrivacyMode.FULL, "shown", "actions"), Triple(NotificationPrivacyMode.SAFE_GENERIC, "hidden", "hiddenActions"),
        )) for (language in listOf("ko", "en")) {
            manager.cancelAll()
            context.getSharedPreferences("phone_alerts", Context.MODE_PRIVATE).edit().clear().commit()
            val local = inLanguage(language)
            poster(local, item.optString("localTitle").ifEmpty { null }).onFrame("env", item.getJSONObject("frame").toString(), privacy)
            val alert = manager.phoneAlerts().single().notification
            val expected = item.getJSONObject(shown).getJSONObject(language)
            val label = "${item.getString("name")} $shown $language"
            assertEquals(label, expected.getString("title"), alert.text(Notification.EXTRA_TITLE))
            assertEquals(label, expected.optString("subtitle").ifEmpty { null }, alert.text(Notification.EXTRA_SUB_TEXT))
            assertEquals(label, expected.getString("body"), alert.text(Notification.EXTRA_TEXT))
            assertEquals(label, expected.getString("body"), alert.text(Notification.EXTRA_BIG_TEXT))
            val words = golden.getJSONObject("words")
            val buttons = item.getJSONArray(actions).let { a -> (0 until a.length()).map { words.getJSONObject("action_" + a.getString(it)).getString(language) } }
            assertEquals(label, buttons, alert.actions.orEmpty().map { it.title.toString() })
            assertEquals(label, "goat." + item.getString("group"), alert.group)
            assertEquals(label, if (item.getString("level") == "time_sensitive") "needs_you" else alert.channelId, alert.channelId)
            // What another person sees on a locked phone.
            val hidden = item.getJSONObject("hidden").getJSONObject(language)
            assertEquals(label, hidden.getString("body"), alert.publicVersion.text(Notification.EXTRA_TEXT))
            assertTrue(label, alert.publicVersion.actions.isNullOrEmpty())
        }
    }

    /** What a person approves is the request, or there is nothing to approve with. */
    @Test fun requestTextIsNeverChangedAndStillApprovable() {
        for (item in golden.getJSONArray("requests").objects().filter { it.has("body") }) {
            val cut = item.getBoolean("bodyCut")
            val shown = present(item.getString("body"), cut)
            assertEquals(item.getString("body"), shown.body)
            assertEquals(if (cut) emptyList() else listOf(PhoneAlertAction.APPROVE, PhoneAlertAction.DENY), shown.actions)
        }
        for (changed in listOf("a ".repeat(200), "rm \u0007 x", "가".repeat(100))) {
            val shown = present(changed, false)
            assertNotEquals(changed, shown.body)
            assertTrue(shown.body.toByteArray().size <= 240)
            assertEquals(emptyList<PhoneAlertAction>(), shown.actions)
        }
    }

    private fun present(body: String, cut: Boolean) = PhoneAlertPresentation.make(
        PhoneAlertFacts("needs_you", title = "t", body = body, detail = "approval", bodyCut = cut, hasRequest = true), NotificationPrivacyMode.FULL,
    ) { it }

    @Test fun theNewestResultOfAConversationWinsAndRequestsNeverReplaceEachOther() {
        post("1", body = "first")
        post("2", body = "second")
        assertEquals("second", manager.phoneAlerts().single().notification.text(Notification.EXTRA_TEXT))
        post("3", thread = "t2", bot = "other")
        assertEquals("another bot keeps its own", 2, manager.phoneAlerts().size)
        post("4", kind = "needs_you", request = "a")
        post("5", kind = "needs_you", request = "b")
        post("6", kind = "turn_completed")
        assertEquals(5, manager.phoneAlerts().size)
    }

    @Test fun aLaterCopyOfAnEventStaysQuietAfterASwipeAndARestart() {
        post("1")
        manager.cancelAll()
        post("1")
        assertEquals(0, manager.phoneAlerts().size)
        post("2")
        assertEquals("env/2", manager.phoneAlerts().single().alertEvent)
    }

    @Test fun eachStackHasASummaryThatGoesWithItsLastAlert() {
        fun summary() = manager.activeNotifications.singleOrNull { PhoneAlertGroups.isSummary(it.notification) }?.notification
        post("1", thread = "t1")
        assertNull("one alert needs no summary", summary())
        for (n in 2..7) post("$n", thread = "t$n")
        assertEquals(5, summary()!!.extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES)!!.size)
        assertEquals("only the alerts sound", Notification.GROUP_ALERT_CHILDREN, summary()!!.groupAlertBehavior)
        assertFalse(summary()!!.publicVersion.extras.toString().contains("Alfred"))
        for (n in 1..7) {
            assertTrue(summary() != null)
            poster().onFrame("env", """{"type":"notification_dismissed","threadId":"t$n","reason":"thread_read"}""", NotificationPrivacyMode.FULL)
        }
        assertEquals(0, manager.activeNotifications.size)
    }

    @Test fun fromTheThirdUpdateInAMinuteOnlyRequestsSound() {
        for (n in 1..3) post("$n", thread = "t$n")
        post("ask", kind = "needs_you", request = "r")
        val quiet = manager.phoneAlerts().associate { it.alertEvent to (it.notification.groupAlertBehavior == Notification.GROUP_ALERT_SUMMARY) }
        assertEquals(mapOf("env/1" to false, "env/2" to false, "env/3" to true, "env/ask" to false), quiet)
        val start = System.currentTimeMillis() + 1_000_000
        assertEquals(listOf(false, false, true, true, false, false), listOf(0, 1_000, 2_000, 59_000, 70_000, 200_000).map { PhoneAlertBurst.isQuiet(context, start + it) })
    }
}
