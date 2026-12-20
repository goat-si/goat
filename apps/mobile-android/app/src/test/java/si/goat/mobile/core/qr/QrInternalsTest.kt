package si.goat.mobile.core.qr

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import si.goat.mobile.features.pairing.qr.QrErrorCorrectionLevel
import si.goat.mobile.features.pairing.qr.QrMatrixDecoder
import si.goat.mobile.features.pairing.qr.QrReedSolomon
import si.goat.mobile.features.pairing.qr.QrVersionTable

class QrInternalsTest {
    @Test
    fun reedSolomonCorrectsUpToHalfEcCodewords() {
        val configs = listOf(
            16 to 10, // Version 1-M (t = 5)
            43 to 26, // Version 10-M (t = 13)
            15 to 30, // Version 40-H (t = 15)
        )
        for ((dataLen, ecLen) in configs) {
            val data = IntArray(dataLen) { i -> ((i * 37 + 19) and 0xFF) }
            val parity = QrReedSolomon.computeParity(data, ecLen)
            val codeword = IntArray(dataLen + ecLen)
            data.copyInto(codeword, 0)
            parity.copyInto(codeword, dataLen)

            // Zero errors
            val clean = codeword.copyOf()
            assertTrue(QrReedSolomon.decode(clean, ecLen))
            assertArrayEquals(codeword, clean)

            // 1..t errors spread across data and parity positions
            val maxCorrectable = ecLen / 2
            for (errCount in 1..maxCorrectable) {
                val corrupted = codeword.copyOf()
                for (e in 0 until errCount) {
                    val pos = (e * 3 + 1) % corrupted.size
                    corrupted[pos] = corrupted[pos] xor (0x55 xor (e * 17 + 1))
                }
                assertTrue(
                    "RS should correct $errCount errors for (data=$dataLen, ec=$ecLen)",
                    QrReedSolomon.decode(corrupted, ecLen),
                )
                assertArrayEquals(codeword, corrupted)
            }

            // t + 1 errors must fail (not silently miscorrect)
            val tooMany = codeword.copyOf()
            for (e in 0..maxCorrectable) {
                val pos = (e * 2) % tooMany.size
                tooMany[pos] = tooMany[pos] xor (0xA3 xor (e + 1))
            }
            assertFalse(
                "RS should reject ${maxCorrectable + 1} errors for (data=$dataLen, ec=$ecLen)",
                QrReedSolomon.decode(tooMany, ecLen),
            )
        }
    }

    @Test
    fun formatInfoBchCorrectsUpTo3BitErrors() {
        for (raw in 0 until 32) {
            val encoded = computeFormatWord(raw)
            assertEquals(raw, QrMatrixDecoder.decodeFormatInfoBits(encoded, encoded))
            // Flip 3 bits in copy 1 and completely corrupt copy 2
            val noisy1 = encoded xor 0b001_0001_0000_0100
            assertEquals(raw, QrMatrixDecoder.decodeFormatInfoBits(noisy1, 0))
            // Flip 3 bits in copy 2 and completely corrupt copy 1
            val noisy2 = encoded xor 0b100_0010_0000_0001
            assertEquals(raw, QrMatrixDecoder.decodeFormatInfoBits(0, noisy2))
        }
    }

    @Test
    fun versionInfoBchCorrectsUpTo3BitErrorsForVersions7To40() {
        for (version in 7..40) {
            val encoded = computeVersionWord(version)
            assertEquals(version, QrMatrixDecoder.decodeVersionInfoBits(encoded)?.versionNumber)
            val noisy = encoded xor 0b010_0000_1000_0000_100
            assertEquals(version, QrMatrixDecoder.decodeVersionInfoBits(noisy)?.versionNumber)
        }
    }

    @Test
    fun versionTableMatchesFunctionPatternGeometryForAll40Versions() {
        for (v in 1..40) {
            val version = QrVersionTable.forVersion(v)
            assertNotNull("Missing version $v", version)
            version!!
            val dim = version.dimension
            assertEquals(17 + 4 * v, dim)
            val fn = version.buildFunctionPattern()
            var freeModules = 0
            for (y in 0 until dim) {
                for (x in 0 until dim) {
                    if (!fn.get(x, y)) freeModules++
                }
            }
            val expectedCodewords = freeModules / 8
            for (level in QrErrorCorrectionLevel.entries) {
                assertEquals(
                    "Codeword count mismatch for v$v-$level",
                    expectedCodewords,
                    version.ecBlocksFor(level).totalCodewords,
                )
            }
        }
    }

    @Test
    fun bitStreamDecodesMixedEciUtf8Iso88591NumericAndAlphanumericSegments() {
        val w = BitWriter()
        // ECI 26 (UTF-8) + Byte segment "고트"
        w.write(0x7, 4)
        w.write(26, 8)
        val utf8Bytes = "고트".toByteArray(Charsets.UTF_8)
        w.write(0x4, 4)
        w.write(utf8Bytes.size, 8)
        for (b in utf8Bytes) w.write(b.toInt() and 0xFF, 8)

        // ECI 3 (ISO-8859-1) + Byte segment "café" (0x63 0x61 0x66 0xE9)
        w.write(0x7, 4)
        w.write(3, 8)
        val latin1Bytes = byteArrayOf(0x63, 0x61, 0x66, 0xE9.toByte())
        w.write(0x4, 4)
        w.write(latin1Bytes.size, 8)
        for (b in latin1Bytes) w.write(b.toInt() and 0xFF, 8)

        // Numeric segment "42019"
        w.write(0x1, 4)
        w.write(5, 10)
        w.write(420, 10)
        w.write(19, 7)

        // Alphanumeric segment "OK/"
        w.write(0x2, 4)
        w.write(3, 9)
        // 'O'=24, 'K'=20 -> 24*45+20 = 1100; '/'=43
        w.write(24 * 45 + 20, 11)
        w.write(43, 6)

        // Terminator
        w.write(0x0, 4)

        val decoded = QrMatrixDecoder.decodeBitStream(w.toByteArray(), versionNumber = 4)
        assertEquals("고트café42019OK/", decoded)
    }

    @Test
    fun bitStreamFallsBackToIso88591WhenByteSegmentIsNotValidUtf8() {
        val w = BitWriter()
        val raw = byteArrayOf('A'.code.toByte(), 0xE9.toByte(), 'Z'.code.toByte())
        w.write(0x4, 4)
        w.write(raw.size, 8)
        for (b in raw) w.write(b.toInt() and 0xFF, 8)
        w.write(0x0, 4)

        assertEquals("AéZ", QrMatrixDecoder.decodeBitStream(w.toByteArray(), versionNumber = 2))
    }

    @Test
    fun bitStreamRejectsInvalidNumericDigits() {
        val w = BitWriter()
        w.write(0x1, 4)
        w.write(3, 10)
        w.write(1023, 10) // >= 1000 is invalid
        assertNull(QrMatrixDecoder.decodeBitStream(w.toByteArray(), versionNumber = 1))
    }

    private fun computeFormatWord(raw5: Int): Int {
        var value = raw5 shl 10
        val poly = 0x537
        val msbPoly = 10
        while (value != 0 && (31 - Integer.numberOfLeadingZeros(value)) >= msbPoly) {
            val shift = (31 - Integer.numberOfLeadingZeros(value)) - msbPoly
            value = value xor (poly shl shift)
        }
        return ((raw5 shl 10) or value) xor 0x5412
    }

    private fun computeVersionWord(version: Int): Int {
        var value = version shl 12
        val poly = 0x1F25
        val msbPoly = 12
        while (value != 0 && (31 - Integer.numberOfLeadingZeros(value)) >= msbPoly) {
            val shift = (31 - Integer.numberOfLeadingZeros(value)) - msbPoly
            value = value xor (poly shl shift)
        }
        return (version shl 12) or value
    }

    private class BitWriter {
        private val out = ByteArrayOutputStream()
        private var current = 0
        private var count = 0

        fun write(value: Int, numBits: Int) {
            for (i in numBits - 1 downTo 0) {
                current = (current shl 1) or ((value ushr i) and 1)
                count++
                if (count == 8) {
                    out.write(current)
                    current = 0
                    count = 0
                }
            }
        }

        fun toByteArray(): ByteArray {
            if (count > 0) {
                out.write(current shl (8 - count))
            }
            return out.toByteArray()
        }
    }
}
