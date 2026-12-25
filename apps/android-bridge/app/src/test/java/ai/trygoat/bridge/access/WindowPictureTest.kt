package ai.trygoat.bridge.access

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import ai.trygoat.bridge.BridgeApplication
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = BridgeApplication::class)
class WindowPictureTest {
    private val size = ScreenSize(200, 400, 1f)
    private fun picture(width: Int, height: Int, color: Int) =
        Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).apply { eraseColor(color) }
    private fun window(id: Int, bounds: Bounds, kind: WindowKind = WindowKind.APPLICATION) =
        UiWindow(id, kind, bounds, isActive = id == 1, "com.example.notes", isSecure = false, root = null)

    private fun compose(windows: List<UiWindow>, pictures: Map<Int, Bitmap>, hidden: List<Bounds> = emptyList()): Bitmap = runBlocking {
        val image = WindowPicture.compose(ScreenRead(size, windows, null)) { pictures[it] }
        assertEquals(200 to 400, image.width to image.height)
        val jpeg = image.toJpeg(hidden, 1_000_000)!!
        BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size)
    }

    @Test
    fun windowsLieWhereTheyAreAndHiddenAreasStayHidden() {
        // A dialog lies above the lower half. Top first, as Android lists them.
        val windows = listOf(window(2, Bounds(100, 200, 200, 300)), window(1, Bounds(0, 200, 200, 400)))
        val pictures = mapOf(1 to picture(200, 200, Color.WHITE), 2 to picture(100, 100, Color.RED))
        val shown = compose(windows, pictures, hidden = listOf(Bounds(0, 300, 60, 400)))
        assertTrue("nothing is above the app", Color.red(shown.getPixel(100, 80)) < 10)
        assertTrue("the app", Color.green(shown.getPixel(50, 250)) > 240)
        assertTrue("the dialog", Color.red(shown.getPixel(150, 250)) > 200 && Color.green(shown.getPixel(150, 250)) < 40)
        assertTrue("the hidden area", Color.red(shown.getPixel(20, 360)) < 10)
    }

    @Test
    fun aPictureThatDoesNotFitItsWindowRefusesTheWholePicture() {
        val windows = listOf(window(1, Bounds(0, 0, 200, 400)))
        for (pictures in listOf(emptyMap(), mapOf(1 to picture(216, 416, Color.WHITE)))) {
            val error = runCatching { compose(windows, pictures) }.exceptionOrNull()
            assertEquals(ErrorCode.SCREENSHOT_FAILED, (error as BridgeException).code)
        }
    }

    @Test
    fun aProtectedKeyboardIsBlack() {
        val windows = listOf(window(2, Bounds(0, 300, 200, 400), WindowKind.INPUT_METHOD), window(1, Bounds(0, 0, 200, 400)))
        val shown = compose(windows, mapOf(1 to picture(200, 400, Color.WHITE)))
        assertTrue(Color.red(shown.getPixel(100, 150)) > 240)
        assertTrue(Color.red(shown.getPixel(100, 360)) < 10)
    }
}
