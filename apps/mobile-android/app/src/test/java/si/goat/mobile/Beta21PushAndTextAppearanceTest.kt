package si.goat.mobile

import android.app.Application
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Bundle
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.sp
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.Duration
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.GoatFcmPushIngressHandler
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatPaletteTheme
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTextAppearanceStore
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import si.goat.mobile.features.prs.files.PullRequestFileFilterPreferences
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsAppearancePrefs
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation

/**
 * Beta .21 lane A11: attention frames carry an events array (A-5), FCM messages reach the shared ingress (P0-3), and the
 * Text size, Code font, Word break and Render math settings reach the theme (P1-66).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class Beta21PushAndTextAppearanceTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val manager = context.getSystemService(NotificationManager::class.java)!!
    private val safe = NotificationPrivacyMode.SAFE_GENERIC

    @After
    fun restoreSharedState() {
        recomposer.cancel()
        composeJob.cancel()
        settingsService().set(toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, false))
        GoatTextAppearanceStore.resetForTests()
        GoatPushMessageHandler.resetForegroundCheckForTests()
    }

    // ---- A-5: attention events[] ----

    private fun event(id: String, sequence: Long, kind: String = "question", thread: String = "thr-$id", request: String? = null) =
        JSONObject()
            .put("eventId", id).put("sequence", sequence).put("kind", kind).put("botId", "goat").put("threadId", thread)
            .put("generation", 1).put("occurredAt", "2026-12-22T00:00:00Z").put("botName", "Goat")
            .apply { request?.let { put("requestId", it); put("request", JSONObject().put("requestId", it).put("threadId", thread).put("kind", "runtime")) } }

    private fun attention(vararg events: JSONObject, gapTo: Long? = null): String = JSONObject()
        .put("type", "attention").put("subId", "sub-1").put("events", JSONArray(events.toList()))
        .apply { gapTo?.let { put("gap", JSONObject().put("from", 1).put("to", it)) } }
        .toString()

    private fun tags() = manager.activeNotifications.map { it.tag }.toSet()

    @Test
    fun a5_everyEventOfAnAttentionFrameBecomesItsOwnAlert() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        poster.onAttention("env", attention(event("a", 1, "question", request = "req-a"), event("b", 2, "finished"), event("c", 3, "failed")), safe)
        assertEquals(setOf("env/a", "env/b", "env/c"), tags())
        val ask = manager.activeNotifications.single { it.tag == "env/a" }.notification
        assertEquals("req-a", ask.extras.getString("goat.request"))
        assertTrue("A question here can also be a decision or a newer kind, so it opens the app", ask.actions.isNullOrEmpty())
        poster.onAttention("env", attention(event("d", 4, "approval", request = "req-d")), safe)
        val approval = manager.activeNotifications.single { it.tag == "env/d" }.notification
        assertEquals(listOf("Approve", "Deny"), approval.actions.map { it.title.toString() })
    }

    @Test
    fun a5_replayedHistoryStaysQuietAfterARestart() {
        PhoneAlertPoster(context, foreground = { false }).onAttention("env", attention(event("a", 1), event("b", 2), gapTo = 4), safe)
        manager.cancelAll()
        val restarted = PhoneAlertPoster(context, foreground = { false })
        restarted.onAttention("env", attention(event("a", 1), event("b", 2), event("late", 4), event("c", 5)), safe)
        assertEquals("only what came after the last seen sequence", setOf("env/c"), tags())
        restarted.onAttention("other", attention(event("a", 1)), safe)
        assertEquals("each machine has its own sequence", setOf("env/c", "other/a"), tags())
    }

    @Test
    fun a5_eventsSeenInTheAppAreNotAnnouncedLater() {
        var inApp = true
        val poster = PhoneAlertPoster(context, foreground = { inApp })
        poster.onAttention("env", attention(event("a", 1)), safe)
        inApp = false
        poster.onAttention("env", attention(event("a", 1), event("b", 2)), safe)
        assertEquals(setOf("env/b"), tags())
    }

    @Test
    fun a5_aBadEventDoesNotStopTheOthers() {
        val poster = PhoneAlertPoster(context, foreground = { false })
        val frame = JSONObject(attention(event("a", 1).put("kind", "brand_new"), event("b", 2).put("sequence", 2.5), event("c", 3)))
        frame.getJSONArray("events").put("not an object").put(event("d", 4))
        poster.onAttention("env", frame.toString(), safe)
        assertEquals(setOf("env/c", "env/d"), tags())
        poster.onAttention("env", attention(), safe)
        assertEquals(2, tags().size)
    }

    @Test
    fun a5_computersThatSendPhoneAlertsAlertThroughThoseOnly() {
        for ((capabilities, expected) in listOf(listOf("phone_alerts/1") to setOf("env/host"), emptyList<String>() to setOf("env/a", "env/host"))) {
            manager.cancelAll()
            context.getSharedPreferences("goat_attention_cursors", Context.MODE_PRIVATE).edit().clear().commit()
            val bridge = FakeNativeClientBridge()
            val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, alertContext = context, ioDispatcher = StandardTestDispatcher())
            val hello = JSONObject().put("type", "phone_hello").put("environmentId", "env").put("label", "Mac")
                .put("hello", JSONObject().put("capabilities", JSONArray(capabilities)))
            bridge.emitInboundFrame("env", "socket", hello.toString())
            client.didBecomeActive()
            client.didEnterBackground()
            bridge.emitInboundFrame("env", "socket", attention(event("a", 1, "question", "t1", "r1")))
            bridge.emitInboundFrame(
                "env", "socket",
                """{"type":"phone_alert","eventId":"host","threadId":"t1","requestId":"r1","kind":"needs_you","viaPush":false}""",
            )
            assertEquals("capabilities $capabilities", expected, tags())
        }
    }

    // ---- P1-66: text appearance ----

    private fun settingsService(): LiveSettingsSuiteService {
        val runtime = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.DEV, onAlertFrame = null, bridge = FakeNativeClientBridge(),
            workspaceFlow = MutableStateFlow(
                WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "Mac", 0, emptyList(), emptyList(), emptyList(), emptyList()),
            ),
            pairingFlow = MutableStateFlow(PairingState.Ready), threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(), hostLookup = { null }, allHostsProvider = { emptyList() },
            ioDispatcher = Dispatchers.Unconfined, clockMs = { 300_000L },
        )
        val unavailable: suspend (String) -> CoreActionResult = { CoreActionResult.Unavailable("test") }
        return LiveSettingsSuiteService(runtime, unavailable, unavailable, unavailable, contextProvider = { context })
    }

    private fun LiveSettingsSuiteService.set(vararg mutations: SettingsMutation): SettingsAppearancePrefs = runBlocking {
        mutations.map { (apply(it) as M4CResult.Success).value.appearance }.last()
    }

    private fun step(id: String, value: Int) = SettingsMutation.Step(id, value)
    private fun toggle(id: String, value: Boolean) = SettingsMutation.Toggle(id, value)

    /** Its own recomposer: Compose's shared one keeps the looper of the first test that drew anything in this process. */
    private val frames = BroadcastFrameClock()
    private val composeJob = Job()
    private val recomposer = Recomposer(composeJob + Dispatchers.Unconfined + frames)
    private var frameNanos = 0L

    private fun settle() = repeat(3) {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        frameNanos += 16_000_000L
        frames.sendFrame(frameNanos)
    }

    private fun compose(content: @Composable () -> Unit) {
        CoroutineScope(composeJob + Dispatchers.Unconfined + frames).launch(start = CoroutineStart.UNDISPATCHED) {
            recomposer.runRecomposeAndApplyChanges()
        }
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContentView(
            ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent(content)
            },
        )
        settle()
    }

    private class Seen(var body: TextStyle? = null, var token: TextStyle? = null, var mono: TextStyle? = null)

    @Composable
    private fun Record(seen: Seen) {
        seen.body = MaterialTheme.typography.bodyLarge
        seen.token = GoatType.Body
        seen.mono = GoatTokens.MonoStyle
    }

    @Test
    fun p1_66_textAndCodeSizeReachAMountedTheme() {
        val service = settingsService()
        val seen = Seen()
        compose { GoatNativeTheme(darkTheme = false) { Record(seen) } }
        assertEquals(15.sp, seen.body!!.fontSize)
        service.set(step(SettingsControlIds.APPEARANCE_TEXT_SIZE, 20))
        settle()
        assertEquals("body text follows Text size", 19.sp, seen.body!!.fontSize)
        assertEquals("static type tokens follow Text size", 19.sp, seen.token!!.fontSize)
        service.set(toggle(SettingsControlIds.APPEARANCE_CODE_CUSTOM, true), step(SettingsControlIds.APPEARANCE_CODE_SIZE, 18))
        settle()
        assertEquals("code follows its own size", 18.sp, seen.mono!!.fontSize)
    }

    @Test
    fun p1_66_curatedPalettesFollowTextSizeToo() {
        val service = settingsService()
        val seen = Seen()
        compose { GoatPaletteTheme(GoatThemePaletteId.entries.first { it != GoatThemePaletteId.STOCK }, darkTheme = true) { Record(seen) } }
        service.set(step(SettingsControlIds.APPEARANCE_TEXT_SIZE, 20))
        settle()
        assertEquals(19.sp, seen.body!!.fontSize)
    }

    @Test
    fun p1_66_appearancePageShowsTheSavedHalfPointTerminalSize() {
        val service = settingsService()
        assertEquals(10.5, service.set(toggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, true)).terminalFontPt, 0.0)
        assertEquals(11.5, service.set(step(SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF, 23)).terminalFontPt, 0.0)
        assertEquals("survives a restart", 11.5, settingsService().set(toggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, true)).terminalFontPt, 0.0)
    }

    @Test
    fun p1_66_everySettingReachesTheCompositionLocal() {
        val service = settingsService()
        var seen: GoatTextAppearance? = null
        compose { GoatNativeTheme(darkTheme = false) { seen = LocalGoatTextAppearance.current } }
        assertEquals(GoatTextAppearance(), seen)
        service.set(
            step(SettingsControlIds.APPEARANCE_TEXT_SIZE, 13), toggle(SettingsControlIds.APPEARANCE_CODE_CUSTOM, true),
            toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, true), toggle(SettingsControlIds.APPEARANCE_RENDER_MATH, false),
        )
        settle()
        assertEquals(GoatTextAppearance(textSizePt = 13, codeFontPt = 12, codeWordBreak = true, renderMath = false), seen)
    }

    @Test
    fun p1_66_theFirstFrameAfterARestartUsesTheSavedSize() {
        settingsService().set(step(SettingsControlIds.APPEARANCE_TEXT_SIZE, 20))
        val bodies = mutableListOf<TextStyle>()
        compose { GoatNativeTheme(darkTheme = false) { bodies += MaterialTheme.typography.bodyLarge } }
        assertEquals("no frame at the default size", setOf(19.sp), bodies.map { it.fontSize }.toSet())
    }

    @Test
    fun p1_66_wordBreakSetsPullRequestDiffWrapWithoutOverridingItsOwnButton() {
        val service = settingsService()
        val diffs = PullRequestFileFilterPreferences.Shared
        service.set(toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, true))
        assertTrue(diffs.codeWordBreak.value)
        diffs.toggleCodeWordBreak()
        service.set(step(SettingsControlIds.APPEARANCE_TEXT_SIZE, 18))
        assertFalse("another setting leaves the diff's own choice alone", diffs.codeWordBreak.value)
        service.set(toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, false))
        assertFalse(diffs.codeWordBreak.value)
    }

    @Test
    fun p1_66_defaultsAreUntouchedAndHangulNeverClipsAtAnySize() {
        assertSame(GoatTokens.TypographySet, GoatTokens.typographyForLocale(Locale.US, GoatTextAppearance()))
        assertEquals(GoatTokens.DefaultMonoStyle, GoatTextAppearance().monoStyle)
        for (size in listOf(4, 11, 13, 16, 19, 22, 40)) for (code in listOf(null, 8, 12, 18)) {
            val appearance = GoatTextAppearance(textSizePt = size, codeFontPt = code)
            val type = GoatTokens.typographyForLocale(Locale.KOREA, appearance)
            for (style in listOf(type.headlineSmall, type.bodyLarge, type.labelSmall, appearance.typeScale.body, appearance.typeScale.mono, appearance.monoStyle)) {
                assertTrue("$size/$code $style", style.fontSize.value >= 8f && style.lineHeight.value / style.fontSize.value >= 1.35f)
            }
        }
        assertEquals("code follows the text size until it has its own", 16.sp, GoatTextAppearance(textSizePt = 20).monoStyle.fontSize)
    }

    // ---- P0-3: FCM ----

    @Test
    fun p0_3_firebaseBuildRegistersARealFirebaseMessagingService() {
        val service = File("src/firebaseDirect/java/si/goat/mobile/core/push/GoatFcmMessagingService.kt")
        assertTrue("the Firebase source set needs the service the manifest names", service.isFile)
        assertTrue(Regex("class GoatFcmMessagingService\\s*:\\s*FirebaseMessagingService\\(\\)").containsMatchIn(service.readText()))
    }

    @Test
    fun p0_3_playServicesMayNotDrawPushesForTheApp() {
        val info = context.packageManager.getApplicationInfo(context.packageName, PackageManager.GET_META_DATA)
        val key = "firebase_messaging_notification_delegation_enabled"
        assertTrue(info.metaData.containsKey(key))
        assertFalse(info.metaData.getBoolean(key, true))
    }

    @Test
    fun p0_3_aNotificationMessageBecomesDataSoTheAppDrawsIt() {
        val intent = Intent("com.google.android.c2dm.intent.RECEIVE")
            .putExtra("gcm.n.e", "1").putExtra("gcm.n.title", "GOAT").putExtra("gcm.notification.body", "Needs you")
            .putExtra("google.message_id", "0:1").putExtra("kind", "needs_you").putExtra("threadId", "t1")
        GoatFcmPushIngressHandler.keepOnlyData(intent)
        assertEquals(setOf("google.message_id", "kind", "threadId"), intent.extras!!.keySet())
    }

    @Test
    fun p0_3_ingressPostsAPushOnceAndDismissesIt() {
        GoatPushMessageHandler.isAppInForeground = { false }
        val ask = mapOf("v" to "1", "kind" to "needs_you", "eventId" to "ev-1", "threadId" to "t1", "environmentId" to "env")
        val ingress = GoatFcmPushIngressHandler(context)
        repeat(2) { ingress.onMessage(ask, "0:$it") }
        assertEquals(setOf("env/ev-1"), tags())
        repeat(2) { ingress.onMessage(ask - "eventId" + ("threadId" to "t2"), "0:same") }
        assertEquals(setOf("env/ev-1", "env/0%3Asame"), tags())
        ingress.onMessage(emptyMap())
        ingress.onMessage(mapOf("kind" to "dismiss", "threadId" to "t1", "environmentId" to "env", "reason" to "request_resolved", "threadOpenAsks" to "0"))
        assertEquals(setOf("env/0%3Asame"), tags())
    }

    @Test
    fun p0_3_theSocketRepeatOfAPushThatArrivedIsDropped() {
        GoatPushMessageHandler.isAppInForeground = { false }
        GoatFcmPushIngressHandler(context).onMessage(mapOf("kind" to "bot_reply", "eventId" to "ev", "threadId" to "t1", "environmentId" to "env"))
        val shown = manager.activeNotifications.single().notification
        PhoneAlertPoster(context, foreground = { false }).onFrame(
            "env", """{"type":"phone_alert","eventId":"ev","threadId":"t1","kind":"bot_reply","viaPush":false}""", safe,
        )
        assertSame("not posted again, which would sound twice", shown, manager.activeNotifications.single().notification)
    }

    @Test
    fun p0_3_tokenRefreshIsSavedFromEitherEntry() {
        GoatFcmPushIngressHandler(context).onNewToken(" token-1 ")
        assertEquals("token-1", GoatPushMessageHandler.readPersistedToken(context))
        GoatFcmPushIngressHandler(context).onServiceExtras(Bundle().apply { putString("token", "token-2") })
        assertEquals("token-2", GoatPushMessageHandler.readPersistedToken(context))
    }
}
