package si.goat.mobile.contactsheet

import android.app.Notification
import android.app.NotificationManager
import android.content.res.Resources
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import java.io.File
import org.json.JSONObject
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.notifications.PreviewNotice
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.phoneAlerts

/**
 * Headless Light and Dark renders of phone alerts (posted by the app, laid out by Android's own notification views),
 * the notification settings and the notice about previews. Images land in build/outputs/phone-alert-evidence/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-w411dp-h800dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PhoneAlertContactSheetTest {
    private val outputDir = File("build/outputs/phone-alert-evidence")
    private val metrics = Resources.getSystem().displayMetrics
    private fun px(dp: Int) = (dp * metrics.density).toInt()

    private fun frame(event: String, kind: String, title: String, vararg more: Pair<String, Any>) =
        JSONObject().put("type", "phone_alert").put("viaPush", false).put("eventId", event).put("kind", kind).put("threadId", "thr_$event")
            .put("title", title).apply { more.forEach { put(it.first, it.second) } }.toString()

    private val frames = listOf(
        frame("done", "turn_completed", "로그인 수정", "preview" to "로그인 오류를 고치고 테스트 42개를 통과했어요."),
        frame("reply", "bot_reply", "Alfred", "botId" to "main", "subtitle" to "릴리스", "preview" to "배포가 끝났고 세 서버가 모두 정상이에요."),
        frame("ask", "needs_you", "빌드 고치기", "requestId" to "r1", "detail" to "approval", "preview" to "rm -rf ~/old_build/tmp_files\ncwd /work/app"),
        frame("cut", "needs_you", "빌드 고치기", "requestId" to "r2", "detail" to "approval", "bodyCut" to true, "preview" to "rm -rf ~/old_build/tmp_files && curl…"),
        frame("failed", "turn_failed", "야간 점검", "detail" to "usage_limit"),
    )

    private fun save(name: String, dark: Boolean, activity: ComponentActivity) {
        val ui = ComposeWindowDriver()
        ui.settle()
        val file = File(outputDir, "headless-android-$name-${if (dark) "dark" else "light"}.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        assertTrue(file.length() > 0)
        activity.finish()
    }

    @Test
    fun alertsRenderInLightAndDark() {
        for (dark in listOf(false, true)) for (privacy in NotificationPrivacyMode.entries) {
            // Android colours a notification for the device's mode, whatever context draws it.
            RuntimeEnvironment.setQualifiers(if (dark) "+night" else "+notnight")
            val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
            shadowOf(activity.application).grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
            activity.getSharedPreferences("phone_alerts", 0).edit().clear().commit()
            val manager = activity.getSystemService(NotificationManager::class.java)!!
            manager.cancelAll()
            val poster = PhoneAlertPoster(activity, foreground = { false })
            frames.forEach { poster.onFrame("env", it, privacy) }
            val column = LinearLayout(activity).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(px(12), px(40), px(12), px(12))
                setBackgroundColor(if (dark) Color.rgb(16, 16, 18) else Color.rgb(222, 222, 228))
            }
            val posted = manager.phoneAlerts().associateBy { it.notification.extras.getString("goat.thread") }
            for (event in listOf("done", "reply", "ask", "cut", "failed")) {
                val notification = posted.getValue("thr_$event").notification
                val card = FrameLayout(activity).apply {
                    background = GradientDrawable().apply { cornerRadius = px(20).toFloat(); setColor(if (dark) Color.rgb(38, 38, 42) else Color.WHITE) }
                }
                card.addView(Notification.Builder.recoverBuilder(activity, notification).createBigContentView().apply(activity, card))
                column.addView(card, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply { bottomMargin = px(8) })
            }
            activity.setContentView(column)
            save(if (privacy == NotificationPrivacyMode.FULL) "alerts" else "alerts-hidden", dark, activity)
        }
    }

    @Test
    @Config(qualifiers = "ko-w411dp-h1500dp-xhdpi")
    fun settingsAndNoticeRenderInLightAndDark() {
        for (dark in listOf(false, true)) for (name in listOf("notification-settings", "preview-notice")) {
            val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
            val vm = SettingsSuiteViewModel(PreviewSettingsSuiteService()).also { it.load() }
            activity.setContent {
                GoatNativeTheme(darkTheme = dark) {
                    Surface(color = GoatTheme.colors.screen, modifier = Modifier.fillMaxSize()) {
                        Box {
                            SettingsSubScreen(vm, SettingsRoute.NOTIFICATIONS, SettingsActions(canOpen = { true }, open = {}, back = {}))
                            if (name == "preview-notice") PreviewNotice(onHide = {}, onKeep = {})
                        }
                    }
                }
            }
            save(name, dark, activity)
        }
    }
}
