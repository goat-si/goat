package si.goat.mobile.core.qr

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.pairing.flow.QrCameraFrame
import java.io.ByteArrayOutputStream
import si.goat.mobile.features.pairing.qr.LumaQrFrameDecoder
import si.goat.mobile.features.pairing.qr.QrDecoder

class QrDecoderTest {
    @Test
    fun decodesGoatPairingPenToken200AtEcLevelM() {
        val pgm = loadPgm("pairing_pen_m.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_PAIRING_PEN, decoded)
    }

    @Test
    fun decodesHttpsUrlWithFragmentToken() {
        val pgm = loadPgm("https_fragment.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_HTTPS_FRAGMENT, decoded)
    }

    @Test
    fun decodesNumericPayload() {
        val pgm = loadPgm("numeric.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_NUMERIC, decoded)
    }

    @Test
    fun decodesAlphanumericPayload() {
        val pgm = loadPgm("alphanumeric.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_ALPHANUMERIC, decoded)
    }

    @Test
    fun decodesVersion12Utf8Code() {
        val pgm = loadPgm("version12.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_VERSION12, decoded)
    }

    @Test
    fun decodesRotatedPerspectiveSkewedBlurredNoisyClutteredPhoto() {
        val pgm = loadPgm("photo_skewed_cluttered.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_PHOTO, decoded)
    }

    @Test
    fun decodesInvertedLightOnDarkQr() {
        val pgm = loadPgm("inverted.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_INVERTED, decoded)
    }

    @Test
    fun decodesMirroredQr() {
        val pgm = loadPgm("mirrored.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertEquals(EXPECTED_MIRRORED, decoded)
    }

    @Test
    fun returnsNullWhenNoQrPresent() {
        val pgm = loadPgm("no_qr.pgm")
        val decoded = QrDecoder.decode(pgm.luma, pgm.width, pgm.height, pgm.width)
        assertNull(decoded)
    }

    @Test
    fun lumaQrFrameDecoderHandlesPaddedRowStrideAndRotationMetadata() {
        val pgm = loadPgm("https_fragment.pgm")
        val paddedStride = pgm.width + 64
        val padded = ByteArray(paddedStride * pgm.height) { 0x5A.toByte() }
        for (y in 0 until pgm.height) {
            System.arraycopy(pgm.luma, y * pgm.width, padded, y * paddedStride, pgm.width)
        }
        val frame = QrCameraFrame(
            lumaBytes = padded,
            width = pgm.width,
            height = pgm.height,
            rowStride = paddedStride,
            rotationDegrees = 90,
        )
        val decoder = LumaQrFrameDecoder()
        assertEquals(EXPECTED_HTTPS_FRAGMENT, decoder.decode(frame))
    }

    @Test
    fun handlesInvalidAndDegenerateInputsSafely() {
        assertNull(QrDecoder.decode(ByteArray(0), 0, 0, 0))
        assertNull(QrDecoder.decode(ByteArray(100), 10, 10, 10))
        assertNull(QrDecoder.decode(ByteArray(100), 64, 64, 32))
        assertNull(QrDecoder.decode(ByteArray(100), 64, 64, 64))
        assertNull(QrDecoder.decode(ByteArray(64 * 64) { 0 }, 64, 64, 64))
        assertNull(QrDecoder.decode(ByteArray(64 * 64) { 0xFF.toByte() }, 64, 64, 64))
    }

    @Test
    fun decodes1280x720CameraFrameUnder150Ms() {
        val src = loadPgm("pairing_pen_m.pgm")
        val frameW = 1280
        val frameH = 720
        val rowStride = 1344 // Realistic aligned YUV stride > width
        val luma = ByteArray(rowStride * frameH) { 140.toByte() }

        // Embed 2x-scaled real QR into center of 1280x720 frame.
        val scale = 2
        val dstW = src.width * scale
        val dstH = src.height * scale
        val offsetX = (frameW - dstW) / 2
        val offsetY = (frameH - dstH) / 2
        for (y in 0 until dstH) {
            val sy = y / scale
            val dstRow = (offsetY + y) * rowStride + offsetX
            val srcRow = sy * src.width
            for (x in 0 until dstW) {
                luma[dstRow + x] = src.luma[srcRow + (x / scale)]
            }
        }

        val frame = QrCameraFrame(luma, frameW, frameH, rowStride, rotationDegrees = 90)
        val decoder = LumaQrFrameDecoder()

        // Warm up JIT once, then measure median of 3 decodes.
        val warmup = decoder.decode(frame)
        assertEquals(EXPECTED_PAIRING_PEN, warmup)

        val timingsMs = LongArray(3)
        for (i in timingsMs.indices) {
            val t0 = System.nanoTime()
            val result = decoder.decode(frame)
            val elapsedMs = (System.nanoTime() - t0) / 1_000_000L
            assertEquals(EXPECTED_PAIRING_PEN, result)
            timingsMs[i] = elapsedMs
        }
        timingsMs.sort()
        val medianMs = timingsMs[1]
        assertTrue(
            "Expected 1280x720 decode < 150 ms, actual median=${medianMs}ms (samples=${timingsMs.toList()})",
            medianMs < 150L,
        )
    }

    private data class PgmImage(
        val width: Int,
        val height: Int,
        val luma: ByteArray,
    )

    private fun loadPgm(fileName: String): PgmImage {
        val stream = requireNotNull(javaClass.getResourceAsStream("/qr/$fileName")) {
            "Missing test fixture /qr/$fileName"
        }
        val bytes = stream.use { input ->
            val out = ByteArrayOutputStream()
            val buf = ByteArray(8192)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                out.write(buf, 0, n)
            }
            out.toByteArray()
        }

        var pos = 0
        fun nextToken(): String {
            while (pos < bytes.size) {
                val c = bytes[pos].toInt() and 0xFF
                if (c == '#'.code) {
                    while (pos < bytes.size && bytes[pos].toInt() != '\n'.code) pos++
                } else if (c <= ' '.code) {
                    pos++
                } else {
                    break
                }
            }
            val start = pos
            while (pos < bytes.size && (bytes[pos].toInt() and 0xFF) > ' '.code) pos++
            return String(bytes, start, pos - start, Charsets.US_ASCII)
        }

        val magic = nextToken()
        assertEquals("P5", magic)
        val width = nextToken().toInt()
        val height = nextToken().toInt()
        val maxVal = nextToken().toInt()
        assertEquals(255, maxVal)
        // Skip the single whitespace delimiter after maxVal.
        pos++
        val pixelCount = width * height
        assertNotNull(bytes)
        assertTrue("PGM truncated for $fileName", bytes.size - pos >= pixelCount)
        return PgmImage(width, height, bytes.copyOfRange(pos, pos + pixelCount))
    }

    companion object {
        private const val TOKEN_200 =
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_" +
                "9876543210zyxwvutsrqponmlkjihgfedcbaZYXWVUTSRQPONMLKJIHGFEDCBA_-" +
                "Goat2PairingPenToken_v2_DeterministicBase64UrlPayload_0123456789" +
                "aBcDeFgH"

        private const val EXPECTED_PAIRING_PEN = "goat2://pair?pen=$TOKEN_200"
        private const val EXPECTED_HTTPS_FRAGMENT =
            "https://pair.goat.si/pair#token=eyJhbGciOiJFUzI1NiJ9.goat2_session_9a8b7c6d5e4f"
        private const val EXPECTED_NUMERIC = "01234567899876543210424242421234567890"
        private const val EXPECTED_ALPHANUMERIC = "HTTPS://PAIR.GOAT.SI/PAIR-2026 \$%*+-./:"
        private const val EXPECTED_VERSION12 =
            "goat2://pair?pen=V12_LongUtf8Payload_고트2모바일페어링테스트_" +
                "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_-" +
                "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_-" +
                "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_-" +
                "END_V12"
        private const val EXPECTED_PHOTO =
            "goat2://pair?pen=PhotoSkewClutterToken_2026_aBcDeFgHiJkLmNoPqRsTuVwXyZ012345"
        private const val EXPECTED_INVERTED =
            "goat2://pair?pen=InvertedLightOnDarkToken_99887766554433221100aabbcc"
        private const val EXPECTED_MIRRORED =
            "goat2://pair?pen=MirroredHorizontalFlipToken_11223344556677889900xxyyzz"
    }
}
