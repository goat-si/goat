package ai.trygoat.bridge.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.activity.ComponentActivity
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.diag.ExitCause
import ai.trygoat.bridge.net.LinkState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

private const val PHONE = "w411dp-h891dp-420dpi"

/** Clicks the real screens and writes a picture of each to build/previews. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = PHONE)
class BridgeScreenTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()

    private val calls = ArrayList<String>()
    private val actions = object : BridgeActions {
        override fun openAppInfo() { calls += "appInfo" }
        override fun confirmAppInfo() { calls += "appInfoDone" }
        override fun openScreenControl() { calls += "screen" }
        override fun openNotificationAccess() { calls += "notifications" }
        override fun openBatteryExemption() { calls += "battery" }
        override fun pasteCode() { calls += "paste" }
        override fun enterCode(text: String) = calls.add("enter")
        override fun confirmPairing() { calls += "confirm" }
        override fun cancelPairing() { calls += "cancel" }
        override fun pause() { calls += "pause" }
        override fun resume() { calls += "resume" }
        override fun revokeAll() { calls += "revoke" }
        override fun setAppAllowed(packageName: String, allowed: Boolean) { calls += "allow $packageName $allowed" }
        override fun dismissExitCause() { calls += "dismiss" }
        override fun setScreenCovered(covered: Boolean) { calls += "cover $covered" }
        override fun setVolumePause(on: Boolean) { calls += "volume $on" }
        override fun copyPhoneId() { calls += "copy" }
    }
    private val ready = SetupState(true, true, true, true, true)

    private fun show(state: BridgeUiState) = compose.setContent { BridgeTheme { BridgeScreen(state, actions) } }

    private fun save(name: String) {
        val folder = File(System.getProperty("bridge.previews")!!).apply { mkdirs() }
        compose.runOnIdle {
            val view = compose.activity.window.decorView
            val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
            view.draw(Canvas(bitmap))
            File(folder, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
    }

    @Test
    fun theFirstOpenStepIsTheCurrentOne() {
        val steps = listOf(
            SetupState(false, false, false, false, false) to SetupStep.APP_INFO,
            SetupState(true, false, false, false, false) to SetupStep.SCREEN_CONTROL,
            SetupState(false, true, false, false, false) to SetupStep.NOTIFICATIONS,
            SetupState(true, true, true, false, false) to SetupStep.BATTERY,
            SetupState(true, true, true, true, false) to SetupStep.PAIRING,
        )
        for ((state, step) in steps) assertEquals(step, state.current)
        assertNull(ready.current)
    }

    @Test
    fun setupLight() {
        show(BridgeUiState(SetupState(true, false, false, false, false)))
        compose.onNodeWithText("Step 2 of 5").assertExists()
        compose.onNodeWithText("Open settings").performClick()
        assertEquals(listOf("screen"), calls)
        save("setup-light")
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-night-420dpi")
    fun setupDark() {
        show(BridgeUiState(SetupState(true, true, true, true, false), needsPairing = true))
        compose.onNodeWithText("Paste code").performClick()
        assertEquals(listOf("paste"), calls)
        save("pairing-dark")
    }

    @Test
    fun aScannedCodeAsksFirst() {
        show(BridgeUiState(ready, pendingAddress = "host.example:8443", replacesPairing = true))
        compose.onNodeWithText("host.example:8443").assertExists()
        compose.onNodeWithText("Cancel").assertHasClickAction()
        compose.onNodeWithText("Connect").performClick()
        assertEquals(listOf("confirm"), calls)
        save("confirm-light")
    }

    private val connected = BridgeUiState(
        ready.copy(batteryExempt = false),
        link = LinkState.CONNECTED,
        exitCause = ExitCause.STOPPED_BY_SYSTEM,
        apps = listOf(
            ProtectedApp("com.example.bank", "Example Bank", allowed = false, sensitive = true),
            ProtectedApp("com.example.notes", "Notes", allowed = true, sensitive = false),
        ),
    )

    @Test
    fun statusLight() {
        show(connected)
        compose.onNodeWithText("Pause").performClick()
        compose.onNodeWithText("Revoke all access").performClick()
        compose.onNodeWithText("Example Bank").performScrollTo().performClick()
        save("status-light")
        compose.onNodeWithText("Notes").assertDoesNotExist()
        compose.onNodeWithText("Show all apps").performScrollTo().performClick()
        compose.onNodeWithText("Notes").performScrollTo().performClick()
        assertEquals(listOf("pause", "revoke", "allow com.example.bank true", "allow com.example.notes false"), calls)
    }

    @Test
    @Config(qualifiers = "ko-w411dp-h891dp-night-420dpi")
    fun statusDarkKorean() {
        assertEquals("ko", RuntimeEnvironment.getApplication().resources.configuration.locales[0].language)
        show(connected.copy(pausedBy = PausedBy.PERSON, exitCause = null))
        compose.onNodeWithText("다시 시작").performClick()
        assertEquals(listOf("resume"), calls)
        save("paused-dark-ko")
    }

    private val working = connected.copy(exitCause = null, apps = emptyList(), screenCovered = false, volumePause = true)

    @Test
    fun theChoicesForWhileTheComputerWorksLight() {
        show(working)
        compose.onNodeWithText("Black screen").performScrollTo().performClick()
        compose.onNodeWithText("Pause with volume down").performScrollTo().performClick()
        assertEquals(listOf("cover true", "volume false"), calls)
        save("choices-light")
    }

    @Test
    @Config(qualifiers = "ko-w411dp-h891dp-night-420dpi")
    fun theChoicesForWhileTheComputerWorksDarkKorean() {
        show(working.copy(screenCovered = null))
        compose.onNodeWithText("검은 화면").assertDoesNotExist()
        compose.onNodeWithText("볼륨 작게 버튼으로 일시정지").performScrollTo().performClick()
        assertEquals(listOf("volume false"), calls)
        save("choices-dark-ko")
    }

    @Test
    @Config(qualifiers = "w411dp-h891dp-night-420dpi")
    fun plainTextIsReadableInTheDark() {
        var ink = Color.Unspecified
        var background = Color.Unspecified
        compose.setContent {
            BridgeTheme {
                ink = LocalContentColor.current
                background = MaterialTheme.colorScheme.background
            }
        }
        compose.waitForIdle()
        val contrast = (ink.luminance() + 0.05f) / (background.luminance() + 0.05f)
        assertTrue("contrast $contrast", contrast >= 4.5f)
    }
}

