package ai.trygoat.bridge.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.activity.ComponentActivity
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import ai.trygoat.bridge.R
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w411dp-h891dp-420dpi")
class ShareScreenTest {
    @get:Rule
    val compose = createAndroidComposeRule<ComponentActivity>()
    private val calls = ArrayList<String>()
    private fun show(state: ShareUiState) =
        compose.setContent { BridgeTheme { ShareScreen(state, { calls += "send" }, { calls += "close" }) } }

    private fun save(name: String) = compose.runOnIdle {
        val view = compose.activity.window.decorView
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        view.draw(Canvas(bitmap))
        val folder = File(System.getProperty("bridge.previews")!!).apply { mkdirs() }
        File(folder, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    @Test
    fun nothingIsSentBeforeThePersonAgrees() {
        show(ShareUiState(listOf("Report.pdf", "Photo.jpg")))
        assertEquals(emptyList<String>(), calls)
        compose.onNodeWithText("Report.pdf").assertExists()
        compose.onNodeWithText("Send").performClick()
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(listOf("send", "close"), calls)
        save("share-light")
    }

    @Test
    @Config(qualifiers = "ko-w411dp-h891dp-night-420dpi")
    fun theQuestionInTheDark() {
        show(ShareUiState(listOf("보고서.pdf")))
        compose.onNodeWithText("보내기").assertExists()
        save("share-dark-ko")
    }

    @Test
    fun aSecondTapCannotSendTwice() {
        show(ShareUiState(listOf("Report.pdf"), copying = true))
        compose.onNodeWithText("Send").assertDoesNotExist()
    }

    @Test
    fun aRefusalOnlyOffersToClose() {
        show(ShareUiState(emptyList(), message = R.string.share_full))
        compose.onNodeWithText("Send").assertDoesNotExist()
        compose.onNodeWithText("Close").performClick()
        assertEquals(listOf("close"), calls)
    }
}
