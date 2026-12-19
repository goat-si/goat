package si.goat.mobile

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadTarget
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import androidx.test.core.app.ApplicationProvider
import si.goat.mobile.core.*

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = android.app.Application::class)
class PhoneAlertDeliveryTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val manager = context.getSystemService(NotificationManager::class.java)!!
    private val frame = """{"type":"phone_alert","eventId":"Aa","threadId":"t1","kind":"bot_reply","preview":"Reply","viaPush":false}"""
    @Test fun genericPublicVersionRoutingAndDuplicateSuppression() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        repeat(2) { poster.onFrame("host", frame, NotificationPrivacyMode.SAFE_GENERIC) }
        val safe = manager.activeNotifications.single().notification
        assertEquals("GOAT", safe.extras.getString(Notification.EXTRA_TITLE))
        assertEquals("New bot reply", safe.extras.getString(Notification.EXTRA_TEXT))
        assertNotNull(safe.contentIntent)
        assertEquals(Notification.VISIBILITY_PRIVATE, safe.visibility)
        poster.onFrame("host", frame.replace("Aa","BB"), NotificationPrivacyMode.FULL)
        assertEquals(2, manager.activeNotifications.size)
        val full = manager.activeNotifications.single { it.notification.extras.getString(Notification.EXTRA_TEXT) == "Reply" }.notification
        assertEquals("New bot reply", full.publicVersion.extras.getString(Notification.EXTRA_TEXT))
    }
    @Test fun suppressForegroundMalformedAndDuplicatePush() {
        PhoneAlertPoster(context, foreground = { true }).onFrame("env",frame,NotificationPrivacyMode.FULL)
        val poster = PhoneAlertPoster(context, foreground = { false }, pushRegistered = { true })
        poster.onFrame("env",frame.replace("false","true"),NotificationPrivacyMode.FULL)
        poster.onFrame("env",frame.replace("\"t1\"","{}"),NotificationPrivacyMode.FULL)
        assertTrue(manager.activeNotifications.isEmpty())
    }
    @Test fun legacyAttentionStripsRequestAndDoesNotUseCachedContent() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onAttention("env", """{"kind":"failed","eventId":"ev","botId":"b","taskId":"x","generation":2,"request":{"threadId":"t","requestId":"q","prompt":"private"}}""", NotificationPrivacyMode.SAFE_GENERIC)
        val n = manager.activeNotifications.single().notification
        assertEquals("Turn failed", n.extras.getString(Notification.EXTRA_TEXT))
        assertFalse(n.extras.toString().contains("private"))
    }
    @Test fun notificationTapLinksResolveToTheIntendedDestinations() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onFrame("env", frame, NotificationPrivacyMode.SAFE_GENERIC)
        val threadIntent = shadowOf(manager.activeNotifications.single().notification.contentIntent).savedIntent
        val threadLink = GoatDeepLink.parse(threadIntent.data.toString()) as GoatDeepLink.Detail
        assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(si.goat.mobile.navigation.GoatThreadRef("env", "t1"))), threadLink.route)
        poster.onFrame("env", frame.replace("\"Aa\"", "\"ev2\"").replace("\"threadId\"", "\"botId\":\"bot-1\",\"threadId\""), NotificationPrivacyMode.SAFE_GENERIC)
        val botIntent = shadowOf(manager.activeNotifications.single { it.tag.endsWith("ev2") }.notification.contentIntent).savedIntent
        val botLink = GoatDeepLink.parse(botIntent.data.toString()) as GoatDeepLink.Detail
        assertEquals(GoatRoute.GoatBot("bot-1", "env"), botLink.route)
    }

    @Test fun malformedOptionalBotIdDoesNotRouteToThread() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onFrame("env", frame.replace("\"threadId\"", "\"botId\":{},\"threadId\""), NotificationPrivacyMode.FULL)
        assertTrue(manager.activeNotifications.isEmpty())
    }

    @Test fun blockedChannelDoesNotPost() {
        manager.createNotificationChannel(android.app.NotificationChannel("bot_replies", "Replies", NotificationManager.IMPORTANCE_NONE))
        PhoneAlertPoster(context, foreground = { false }).onFrame("env", frame, NotificationPrivacyMode.FULL)
        assertTrue(manager.activeNotifications.isEmpty())
    }

    @Test fun localAlertPreferenceDefaultsOnAndPersistsAcrossInstances() {
        val prefs = PhoneAlertPreferences(context)
        assertTrue(prefs.enabled)
        prefs.enabled = false
        assertFalse(PhoneAlertPreferences(context).enabled)
        prefs.enabled = true
        assertTrue(PhoneAlertPreferences(context).enabled)
    }

    @Test fun devicePreferenceSuppressesBothFeedsAndCanBeReenabled() {
        val preferences = PhoneAlertPreferences(context)
        preferences.enabled = false
        val poster = PhoneAlertPoster(context, foreground = { false })
        val attention = """{"kind":"failed","eventId":"legacy","botId":"b","taskId":"x","generation":2}"""
        poster.onFrame("env", frame, NotificationPrivacyMode.SAFE_GENERIC)
        poster.onAttention("env", attention, NotificationPrivacyMode.SAFE_GENERIC)
        assertTrue(manager.activeNotifications.isEmpty())
        preferences.enabled = true
        poster.onFrame("env", frame, NotificationPrivacyMode.SAFE_GENERIC)
        poster.onAttention("env", attention, NotificationPrivacyMode.SAFE_GENERIC)
        assertEquals(2, manager.activeNotifications.size)
    }

}
