package si.goat.mobile.features.media.studio

import android.os.Looper
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem
import si.goat.mobile.core.media.MediaOperation
import java.time.Duration
import kotlin.math.abs

/**
 * P0-11: at fit size a one-finger drag on a photo belongs to the gallery pager (sideways) and to drag-to-dismiss (down).
 * The photo's zoom used to take every drag past the touch slop, so neither moved.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w400dp-h800dp-mdpi")
class MediaViewerPageGestureTest {
    private var controller: ActivityController<ComponentActivity>? = null
    private lateinit var pager: PagerState
    private var dragged = 0f
    private var dragEnded = 0
    private val zoomReports = mutableListOf<Boolean>()

    @After
    fun tearDown() {
        controller?.pause()?.stop()?.destroy()
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    fun aSidewaysDragAtFitSizeTurnsThePage() {
        show()
        drag(fromX = 340f, toX = 60f, fromY = 400f, toY = 400f)
        settle()
        assertEquals(1, pager.currentPage)
        assertTrue("a sideways drag is no dismiss drag: $dragged", abs(dragged) < 1f)
    }

    @Test
    fun aDownwardDragAtFitSizeReachesDragToDismiss() {
        show()
        drag(fromX = 200f, toX = 200f, fromY = 200f, toY = 500f)
        settle()
        assertTrue("the dismiss drag saw $dragged px", dragged > 200f)
        assertEquals(1, dragEnded)
        assertEquals(0, pager.currentPage)
    }

    @Test
    fun aPinchStillZoomsThePhoto() {
        show()
        pinch(centerX = 200f, centerY = 400f, fromHalf = 40f, toHalf = 160f)
        settle()
        assertTrue("zoom reports: $zoomReports", zoomReports.lastOrNull() == true)
        assertEquals(0, pager.currentPage)
    }

    private fun item(id: String) = MediaLibraryItem(
        id = id,
        kind = MediaKind.IMAGE,
        operation = MediaOperation.entries.first(),
        prompt = "photo $id",
        provider = "test",
        model = "test",
        createdAtMs = 1L,
        fileName = "$id.png",
        mimeType = "image/png",
        inputPath = "/$id.png",
        url = "https://example.invalid/$id.png",
    )

    private fun show() {
        val items = listOf(item("a"), item("b"))
        controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        controller!!.get().setContent {
            pager = rememberPagerState(pageCount = { items.size })
            Box(Modifier.fillMaxSize()) {
                HorizontalPager(state = pager, modifier = Modifier.fillMaxSize()) { page ->
                    ViewerMediaPage(
                        item = items[page],
                        active = true,
                        environmentId = "env-1",
                        hostCalls = object : MediaHostCalls {},
                        loadMediaBitmap = { ImageBitmap(64, 64) },
                        onZoomChanged = { zoomReports += it },
                        onVerticalDrag = { dragged += it },
                        onVerticalDragEnd = { dragEnded++ },
                    )
                }
            }
        }
        settle()
    }

    private fun settle() = repeat(6) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200)) }

    private fun dispatch(event: MotionEvent) {
        event.source = InputDevice.SOURCE_TOUCHSCREEN
        controller!!.get().window.decorView.dispatchTouchEvent(event)
        event.recycle()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    private fun drag(fromX: Float, toX: Float, fromY: Float, toY: Float, steps: Int = 12) {
        val down = SystemClock.uptimeMillis()
        dispatch(MotionEvent.obtain(down, down, MotionEvent.ACTION_DOWN, fromX, fromY, 0))
        for (step in 1..steps) {
            val x = fromX + (toX - fromX) * step / steps
            val y = fromY + (toY - fromY) * step / steps
            dispatch(MotionEvent.obtain(down, down + step * 16L, MotionEvent.ACTION_MOVE, x, y, 0))
        }
        dispatch(MotionEvent.obtain(down, down + (steps + 1) * 16L, MotionEvent.ACTION_UP, toX, toY, 0))
    }

    private fun pinch(centerX: Float, centerY: Float, fromHalf: Float, toHalf: Float, steps: Int = 12) {
        val down = SystemClock.uptimeMillis()
        val properties = Array(2) { index -> MotionEvent.PointerProperties().apply { id = index; toolType = MotionEvent.TOOL_TYPE_FINGER } }
        fun coords(half: Float) = arrayOf(
            MotionEvent.PointerCoords().apply { x = centerX - half; y = centerY; pressure = 1f; size = 1f },
            MotionEvent.PointerCoords().apply { x = centerX + half; y = centerY; pressure = 1f; size = 1f },
        )
        fun event(at: Long, action: Int, count: Int, half: Float) = MotionEvent.obtain(
            down, at, action, count, properties.copyOfRange(0, count), coords(half).copyOfRange(0, count),
            0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0,
        )
        dispatch(event(down, MotionEvent.ACTION_DOWN, 1, fromHalf))
        dispatch(event(down + 8, MotionEvent.ACTION_POINTER_DOWN or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2, fromHalf))
        for (step in 1..steps) {
            dispatch(event(down + 8 + step * 16L, MotionEvent.ACTION_MOVE, 2, fromHalf + (toHalf - fromHalf) * step / steps))
        }
        val end = down + 8 + (steps + 1) * 16L
        dispatch(event(end, MotionEvent.ACTION_POINTER_UP or (1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2, toHalf))
        dispatch(event(end + 8, MotionEvent.ACTION_UP, 1, toHalf))
    }
}
