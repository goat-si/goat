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
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.PhoneAlertPreferences
import si.goat.mobile.core.push.postSettingsTest
import si.goat.mobile.core.push.prepareAlertPermission

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = android.app.Application::class)
class PhoneAlertDeliveryTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val manager = context.getSystemService(NotificationManager::class.java)!!
    private val frame = """{"type":"phone_alert","eventId":"Aa","threadId":"t1","kind":"bot_reply","preview":"Reply","viaPush":false}"""
    @Test fun genericPublicVersionRoutingAndDuplicateSuppression() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        repeat(2) { poster.onFrame("host", frame, NotificationPrivacyMode.SAFE_GENERIC) }
        val safe = manager.phoneAlerts().single().notification
        assertEquals("GOAT", safe.extras.getString(Notification.EXTRA_TITLE))
        assertEquals("New reply", safe.extras.getString(Notification.EXTRA_TEXT))
        assertNotNull(safe.contentIntent)
        assertEquals(Notification.VISIBILITY_PRIVATE, safe.visibility)
        poster.onFrame("host", frame.replace("Aa","BB").replace("t1","t2"), NotificationPrivacyMode.FULL)
        assertEquals(2, manager.phoneAlerts().size)
        val full = manager.phoneAlerts().single { it.notification.extras.getString(Notification.EXTRA_TEXT) == "Reply" }.notification
        assertEquals("New reply", full.publicVersion.extras.getString(Notification.EXTRA_TEXT))
    }
    @Test fun suppressForegroundMalformedAndDuplicatePush() {
        PhoneAlertPoster(context, foreground = { true }).onFrame("env",frame,NotificationPrivacyMode.FULL)
        val poster = PhoneAlertPoster(context, foreground = { false }, pushRegistered = { it == "env" })
        poster.onFrame("env",frame.replace("false","true"),NotificationPrivacyMode.FULL)
        poster.onFrame("env",frame.replace("\"t1\"","{}"),NotificationPrivacyMode.FULL)
        assertTrue(manager.phoneAlerts().isEmpty())
        // That push comes from "env" only. No push will come for a computer this phone is not registered with.
        poster.onFrame("other",frame.replace("false","true"),NotificationPrivacyMode.FULL)
        assertEquals("other", manager.phoneAlerts().single().notification.extras.getString("goat.host"))
    }
    @Test fun legacyAttentionStripsRequestAndDoesNotUseCachedContent() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onAttention("env", """{"kind":"failed","eventId":"ev","botId":"b","taskId":"x","generation":2,"request":{"threadId":"t","requestId":"q","prompt":"private"}}""", NotificationPrivacyMode.SAFE_GENERIC)
        val n = manager.phoneAlerts().single().notification
        assertEquals("A task stopped", n.extras.getString(Notification.EXTRA_TEXT))
        assertFalse(n.extras.toString().contains("private"))
    }
    @Test fun notificationTapLinksResolveToTheIntendedDestinations() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onFrame("env", frame, NotificationPrivacyMode.SAFE_GENERIC)
        val threadIntent = shadowOf(manager.phoneAlerts().single().notification.contentIntent).savedIntent
        val threadLink = GoatDeepLink.parse(threadIntent.data.toString()) as GoatDeepLink.Detail
        assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(si.goat.mobile.navigation.GoatThreadRef("env", "t1"))), threadLink.route)
        poster.onFrame("env", frame.replace("\"Aa\"", "\"ev2\"").replace("\"threadId\"", "\"botId\":\"bot-1\",\"threadId\""), NotificationPrivacyMode.SAFE_GENERIC)
        val botIntent = shadowOf(manager.alertOf("ev2").notification.contentIntent).savedIntent
        val botLink = GoatDeepLink.parse(botIntent.data.toString()) as GoatDeepLink.Detail
        // A bot has several chats. The thread names the one that answered, and the navigator opens it as that bot's chat.
        assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(si.goat.mobile.navigation.GoatThreadRef("env", "t1"))), botLink.route)
        poster.onAttention("env", """{"kind":"failed","eventId":"ev3","botId":"bot-1","taskId":"task","generation":2}""", NotificationPrivacyMode.SAFE_GENERIC)
        val legacy = shadowOf(manager.alertOf("ev3").notification.contentIntent).savedIntent
        assertEquals(GoatRoute.GoatBot("bot-1", "env"), (GoatDeepLink.parse(legacy.data.toString()) as GoatDeepLink.Detail).route)
        poster.onAttention("env", """{"kind":"finished","eventId":"ev4","botId":"bot-1","threadId":"t2","generation":2}""", NotificationPrivacyMode.SAFE_GENERIC)
        val attention = shadowOf(manager.alertOf("ev4").notification.contentIntent).savedIntent
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(si.goat.mobile.navigation.GoatThreadRef("env", "t2"))),
            (GoatDeepLink.parse(attention.data.toString()) as GoatDeepLink.Detail).route,
        )
    }

    @Test fun malformedOptionalBotIdIsOmittedWithoutLosingTheThreadAlert() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onFrame("env", frame.replace("\"threadId\"", "\"botId\":{},\"threadId\""), NotificationPrivacyMode.FULL)
        val intent = shadowOf(manager.phoneAlerts().single().notification.contentIntent).savedIntent
        assertFalse(intent.hasExtra("botId"))
        assertEquals("t1", intent.getStringExtra("threadId"))
    }

    @Test fun blockedChannelDoesNotPost() {
        manager.createNotificationChannel(android.app.NotificationChannel("bot_replies", "Replies", NotificationManager.IMPORTANCE_NONE))
        PhoneAlertPoster(context, foreground = { false }).onFrame("env", frame, NotificationPrivacyMode.FULL)
        assertTrue(manager.phoneAlerts().isEmpty())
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
        assertTrue(manager.phoneAlerts().isEmpty())
        preferences.enabled = true
        poster.onFrame("env", frame, NotificationPrivacyMode.SAFE_GENERIC)
        poster.onAttention("env", attention, NotificationPrivacyMode.SAFE_GENERIC)
        assertEquals(2, manager.phoneAlerts().size)
    }


    @Test fun firstConnectionStartsHostDeliveryAndBackgroundChangesPresence() {
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, alertContext = context,
            ioDispatcher = kotlinx.coroutines.test.StandardTestDispatcher())
        bridge.emitInboundFrame("env", "socket", """{"type":"phone_hello","environmentId":"env","label":"Mac"}""")
        client.didBecomeActive()
        client.didEnterBackground()
        val frames = bridge.sentRawTextFrames.map { org.json.JSONObject(it.second) }.filter { it.optString("type") == "set_client_presence" }
        assertTrue(frames.size >= 2)
        assertFalse(frames.last().getBoolean("visible"))
        assertTrue(frames.last().getLong("seq") > frames.first().getLong("seq"))
        bridge.emitInboundFrame("env", "stale", frame)
        assertTrue(manager.phoneAlerts().isEmpty())
        bridge.emitInboundFrame("env", "socket", frame)
        assertEquals(1, manager.phoneAlerts().size)
    }

    @Test fun dismissReadLeavesAsksAndOtherMachinesAlone() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        val safe = NotificationPrivacyMode.SAFE_GENERIC
        poster.onFrame("env", frame, safe)
        poster.onFrame("env", frame.replace("Aa","ask").replace("bot_reply","needs_you"), safe)
        poster.onFrame("other", frame, safe)
        val read = """{"type":"notification_dismissed","threadId":"t1","reason":"thread_read","threadOpenAsks":1}"""
        poster.onFrame("env", read, safe)
        assertEquals(2, manager.phoneAlerts().size)
        poster.onFrame("env", read.replace("thread_read","request_resolved").replace(":1}",":0}"), safe)
        assertEquals(1, manager.phoneAlerts().size)
        assertEquals("other", manager.phoneAlerts().single().notification.extras.getString("goat.host"))
    }

    @Config(sdk = [33])
    @Test fun permissionIsRequestedOnlyOnceAutomaticallyAndOnlyWithChannels() {
        val app = ApplicationProvider.getApplicationContext<android.app.Application>()
        shadowOf(app).denyPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        val prefs = PhoneAlertPreferences(app)
        prefs.enabled = false
        assertFalse(prepareAlertPermission(app, true))
        prefs.enabled = true
        assertTrue(prepareAlertPermission(app, true))
        assertNotNull(manager.getNotificationChannel("needs_you"))
        assertFalse(prepareAlertPermission(app, true))
        assertTrue(prepareAlertPermission(app, false))
        PhoneAlertPoster(app, foreground = { false }).onFrame("env", frame, NotificationPrivacyMode.FULL)
        assertTrue(manager.phoneAlerts().isEmpty())
    }

    @Test fun explicitSettingsTestUsesNeedsYouChannelWithNoPrivateData() {
        val preferences = PhoneAlertPreferences(context)
        preferences.enabled = false
        assertFalse(postSettingsTest(context))
        preferences.enabled = true
        assertTrue(postSettingsTest(context))
        val test = manager.phoneAlerts().single().notification
        assertEquals("needs_you", test.channelId)
        assertEquals("GOAT test notification", test.extras.getString(Notification.EXTRA_TITLE))
    }

    @Test fun dismissalUsesAndroidNotificationsEvenAfterProcessRestart() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        val safe = NotificationPrivacyMode.SAFE_GENERIC
        val ask = org.json.JSONObject(frame).put("kind","needs_you").put("requestId","r1").toString()
        poster.onFrame("env", ask, safe)
        poster.onFrame("env", ask.replace("Aa", "second").replace("r1", "r2"), safe)
        val restarted = PhoneAlertPoster(context, foreground = { true })
        restarted.onFrame("env", """{"type":"notification_dismissed","threadId":"t1","requestId":"r1","reason":"request_resolved","threadOpenAsks":1}""", safe)
        assertEquals("env/second", manager.phoneAlerts().single().alertEvent)
    }

    @Test fun wireIdsWithDelimitersKeepBothOriginalIds() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onFrame("org::mac", frame.replace("t1", "raw::id"), NotificationPrivacyMode.SAFE_GENERIC)
        val intent = shadowOf(manager.phoneAlerts().single().notification.contentIntent).savedIntent
        val link = GoatDeepLink.parse(intent.data.toString()) as GoatDeepLink.Detail
        assertEquals(si.goat.mobile.navigation.GoatThreadRef("org::mac", "raw::id"), link.route.threadRef)
    }

    @Test fun aThreadThisPhoneKnowsNamesTheAlertOfAnOlderComputer() {
        val poster = PhoneAlertPoster(context, foreground = { false }) { _, _ -> "Inbox" }
        poster.onFrame("env", frame, NotificationPrivacyMode.FULL)
        val alert = manager.phoneAlerts().single().notification
        assertEquals("Inbox", alert.extras.getString(Notification.EXTRA_TITLE))
        assertEquals("Reply", alert.extras.getString(Notification.EXTRA_TEXT))
        assertEquals("GOAT", alert.publicVersion.extras.getString(Notification.EXTRA_TITLE))
    }
}
