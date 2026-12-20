package si.goat.mobile.features.richcontent.media

import android.graphics.Bitmap
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import java.io.ByteArrayOutputStream

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MediaDecodingTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private fun makePngBytes(width: Int, height: Int): ByteArray {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)
        bitmap.recycle()
        return out.toByteArray()
    }

    @Test
    fun decodeBoundedBitmap_decodesValidPngAndRejectsEmptyBytes() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val png = makePngBytes(64, 32)
        val decoded = decodeBoundedBitmap(png, maxDimensionPx = 2048, dispatcher = dispatcher)
        assertNotNull(decoded)
        assertEquals(64, decoded!!.width)
        assertEquals(32, decoded.height)
        decoded.recycle()

        // Bounds-constrained decode respects inSampleSize (64x32 -> max 32 => sampleSize=2 => 32x16)
        val downsampled = decodeBoundedBitmap(png, maxDimensionPx = 32, dispatcher = dispatcher)
        assertNotNull(downsampled)
        assertTrue(downsampled!!.width <= 32)
        assertTrue(downsampled.height <= 32)
        downsampled.recycle()

        assertNull(decodeBoundedBitmap(ByteArray(0), dispatcher = dispatcher))
    }

    @Test
    fun isSvgPayloadAndDecodeSvgXml_handlesMimeSourceSniffingAndSizeCap() {
        val svgBytes = """<svg viewBox="0 0 10 10"><rect width="10" height="10"/></svg>""".toByteArray()
        assertTrue(isSvgPayload("diagram.svg", "application/octet-stream", svgBytes))
        assertTrue(isSvgPayload("asset", "image/svg+xml", svgBytes))
        assertTrue(isSvgPayload("asset", "application/octet-stream", svgBytes))
        assertFalse(isSvgPayload("photo.png", "image/png", byteArrayOf(0x89.toByte(), 0x50)))

        assertNotNull(decodeSvgXml(svgBytes))
        assertNull(decodeSvgXml("<html><body>hi</body></html>".toByteArray()))
        val oversized = ByteArray(MAX_SVG_XML_BYTES + 1) { ' '.code.toByte() }
        assertNull(decodeSvgXml(oversized))
    }

    @Test
    fun loadAndDecodeMedia_routesRasterSvgAndFailure() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val png = makePngBytes(24, 24)
        val raster = loadAndDecodeMedia("shot.png", "image/png", dispatcher = dispatcher) {
            HostCallResult.Success(HostMediaPayload("shot.png", "image/png", png))
        }
        assertTrue(raster is DecodedMedia.Raster)
        (raster as DecodedMedia.Raster).bitmap.recycle()

        val svgBytes = """<svg width="20" height="20"></svg>""".toByteArray()
        val svg = loadAndDecodeMedia("icon.svg", "image/svg+xml", dispatcher = dispatcher) {
            HostCallResult.Success(HostMediaPayload("icon.svg", "image/svg+xml", svgBytes))
        }
        assertTrue(svg is DecodedMedia.Svg)

        val failed = loadAndDecodeMedia("missing.png", "image/png", dispatcher = dispatcher) {
            HostCallResult.Failure(HostCallError(code = "not_found", message = "Missing file"))
        }
        assertEquals(DecodedMedia.Failed("Missing file"), failed)
    }
}
