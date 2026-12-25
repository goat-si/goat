package si.goat.mobile.features.devtools.terminal

import android.view.MotionEvent
import android.view.View
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.viewinterop.AndroidView
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/** The pinch around a view that, like the terminal's canvas, asks its parents to leave its touches alone. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class TerminalPinchTest {
    private val sizes = mutableListOf<Double>()
    private val seen = mutableListOf<Int>()
    private lateinit var root: View
    private var now = 0L

    private fun show(sizePt: Double = 10.0) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        activity.setContent {
            GoatNativeTheme {
                TerminalPinchBox(sizePt, sizes::add, Modifier.fillMaxSize()) {
                    AndroidView(factory = { context ->
                        object : View(context) {
                            override fun onTouchEvent(event: MotionEvent): Boolean {
                                seen += event.actionMasked
                                if (event.actionMasked == MotionEvent.ACTION_DOWN) parent?.requestDisallowInterceptTouchEvent(true)
                                return true
                            }
                        }
                    }, modifier = Modifier.fillMaxSize())
                }
            }
        }
        Robolectric.flushForegroundThreadScheduler()
        root = activity.window.decorView
    }

    /** Fingers at y 400, side by side at the given x. */
    private fun touch(action: Int, vararg xs: Float, y: Float = 400f, after: Long = 16) {
        now += after
        val properties = Array(xs.size) { MotionEvent.PointerProperties().apply { id = it; toolType = MotionEvent.TOOL_TYPE_FINGER } }
        val coords = Array(xs.size) { MotionEvent.PointerCoords().apply { x = xs[it]; this.y = y; pressure = 1f; size = 1f } }
        val event = MotionEvent.obtain(0L, now, action, xs.size, properties, coords, 0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0)
        root.dispatchTouchEvent(event)
        event.recycle()
        Robolectric.flushForegroundThreadScheduler()
    }

    private val secondDown = MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)
    private val secondUp = MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT)

    private fun twoFingersDown(restedFor: Long = 16) {
        touch(MotionEvent.ACTION_DOWN, 100f)
        touch(secondDown, 100f, 300f, after = restedFor)
        touch(MotionEvent.ACTION_MOVE, 100f, 300f)
    }

    @Test
    fun aPinchAppliesOneSizeWhenTheFingersLift() {
        show()
        twoFingersDown()
        touch(MotionEvent.ACTION_MOVE, 100f, 320f)
        touch(MotionEvent.ACTION_MOVE, 100f, 340f)
        assertEquals("nothing is resized while the fingers move", emptyList<Double>(), sizes)
        touch(secondUp, 100f, 340f)
        touch(MotionEvent.ACTION_UP, 100f)
        assertEquals(listOf(12.0), sizes)
        assertTrue("the terminal drops the scroll it had begun", MotionEvent.ACTION_CANCEL in seen)
    }

    @Test
    fun aFingerThatComesBackElsewhereDoesNotJump() {
        show()
        twoFingersDown()
        touch(MotionEvent.ACTION_MOVE, 100f, 340f)
        touch(secondUp, 100f, 340f)
        touch(secondDown, 100f, 700f)
        touch(MotionEvent.ACTION_MOVE, 100f, 700f)
        touch(secondUp, 100f, 700f)
        touch(MotionEvent.ACTION_UP, 100f)
        assertEquals(listOf(12.0), sizes)
    }

    @Test
    fun twoFingersThatScrollStayWithTheTerminal() {
        show()
        twoFingersDown()
        touch(MotionEvent.ACTION_MOVE, 100f, 306f, y = 300f)
        touch(MotionEvent.ACTION_MOVE, 100f, 304f, y = 200f)
        touch(secondUp, 100f, 304f, y = 200f)
        touch(MotionEvent.ACTION_UP, 100f, y = 200f)
        assertEquals(emptyList<Double>(), sizes)
        assertFalse(MotionEvent.ACTION_CANCEL in seen)
        assertTrue(MotionEvent.ACTION_MOVE in seen)
    }

    @Test
    fun aFingerThatRestedIsSelectingText() {
        show()
        twoFingersDown(restedFor = 900)
        touch(MotionEvent.ACTION_MOVE, 100f, 380f)
        touch(secondUp, 100f, 380f)
        touch(MotionEvent.ACTION_UP, 100f)
        assertEquals(emptyList<Double>(), sizes)
        assertFalse(MotionEvent.ACTION_CANCEL in seen)
    }

    @Test
    fun aCancelledPinchKeepsTheSize() {
        show()
        twoFingersDown()
        touch(MotionEvent.ACTION_MOVE, 100f, 360f)
        touch(MotionEvent.ACTION_CANCEL, 100f, 360f)
        assertEquals(emptyList<Double>(), sizes)
    }

    @Test
    fun theNextPinchStartsAtTheCurrentSize() {
        show(14.0)
        twoFingersDown()
        touch(MotionEvent.ACTION_MOVE, 100f, 400f)
        touch(secondUp, 100f, 400f)
        touch(MotionEvent.ACTION_UP, 100f)
        assertEquals("14 pt is the largest size", emptyList<Double>(), sizes)
    }
}
