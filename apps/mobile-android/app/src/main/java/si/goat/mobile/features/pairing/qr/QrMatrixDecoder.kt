package si.goat.mobile.features.pairing.qr

import java.nio.ByteBuffer
import java.nio.charset.Charset
import java.nio.charset.CodingErrorAction

/**
 * Decodes a sampled square `dimension x dimension` QR [QrBitMatrix] into a UTF-8/ISO-8859-1 text
 * payload: format info (BCH 15,5), version info (BCH 18,6 for v7..40), data unmasking, zigzag
 * codeword extraction, Reed-Solomon block correction, and bit-stream segment decoding (Numeric,
 * Alphanumeric, Byte, ECI, Kanji, FNC1, Structured Append).
 */
internal object QrMatrixDecoder {
    private const val FORMAT_MASK = 0x5412
    private const val FORMAT_BCH_POLY = 0x537
    private const val VERSION_BCH_POLY = 0x1F25
    private const val ALPHANUMERIC_CHARS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:"

    // All 32 valid 15-bit masked format codewords indexed by 5-bit raw format `(ecBits << 3) | mask`.
    private val FORMAT_CODEWORDS: IntArray = IntArray(32) { raw ->
        computeBch(raw, 10, FORMAT_BCH_POLY) xor FORMAT_MASK
    }

    // All 34 valid 18-bit version codewords for versions 7..40 (index = version - 7).
    private val VERSION_CODEWORDS: IntArray = IntArray(34) { idx ->
        computeBch(idx + 7, 12, VERSION_BCH_POLY)
    }

    /** Attempts decoding [matrix] normally, then transposed (mirrored). */
    fun decode(matrix: QrBitMatrix): String? {
        decodeOriented(matrix)?.let { return it }
        return decodeOriented(matrix.transposedCopy())
    }

    private fun decodeOriented(matrix: QrBitMatrix): String? {
        val dim = matrix.width
        if (dim != matrix.height || dim < 21 || dim > 177 || (dim and 3) != 1) return null

        val version = readVersion(matrix) ?: return null
        if (version.dimension != dim) return null

        val format = readFormatInfo(matrix) ?: return null
        val ecLevel = QrErrorCorrectionLevel.fromFormatBits(format ushr 3)
        val mask = format and 0x07

        val rawCodewords = readCodewords(matrix, version, mask) ?: return null
        val dataBytes = correctAndExtractDataBytes(rawCodewords, version, ecLevel) ?: return null
        return decodeBitStream(dataBytes, version.versionNumber)
    }

    internal fun decodeFormatInfoBits(bits1: Int, bits2: Int): Int? {
        var bestRaw = -1
        var bestDist = Int.MAX_VALUE
        for (raw in 0 until 32) {
            val code = FORMAT_CODEWORDS[raw]
            if (bits1 == code || bits2 == code) return raw
            val d1 = Integer.bitCount(bits1 xor code)
            if (d1 < bestDist) {
                bestDist = d1
                bestRaw = raw
            }
            val d2 = Integer.bitCount(bits2 xor code)
            if (d2 < bestDist) {
                bestDist = d2
                bestRaw = raw
            }
        }
        return if (bestDist <= 3) bestRaw else null
    }

    internal fun decodeVersionInfoBits(bits: Int): QrVersion? {
        var bestVersion = -1
        var bestDist = Int.MAX_VALUE
        for (idx in VERSION_CODEWORDS.indices) {
            val code = VERSION_CODEWORDS[idx]
            if (bits == code) return QrVersionTable.forVersion(idx + 7)
            val dist = Integer.bitCount(bits xor code)
            if (dist < bestDist) {
                bestDist = dist
                bestVersion = idx + 7
            }
        }
        return if (bestDist <= 3) QrVersionTable.forVersion(bestVersion) else null
    }

    private fun readFormatInfo(matrix: QrBitMatrix): Int? {
        val dim = matrix.width
        var bits1 = 0
        for (i in 0..5) bits1 = copyBit(matrix, i, 8, bits1)
        bits1 = copyBit(matrix, 7, 8, bits1)
        bits1 = copyBit(matrix, 8, 8, bits1)
        bits1 = copyBit(matrix, 8, 7, bits1)
        for (j in 5 downTo 0) bits1 = copyBit(matrix, 8, j, bits1)

        var bits2 = 0
        for (j in dim - 1 downTo dim - 7) bits2 = copyBit(matrix, 8, j, bits2)
        for (i in dim - 8 until dim) bits2 = copyBit(matrix, i, 8, bits2)

        return decodeFormatInfoBits(bits1, bits2)
            ?: decodeFormatInfoBits(bits1 xor FORMAT_MASK, bits2 xor FORMAT_MASK)
    }

    private fun readVersion(matrix: QrBitMatrix): QrVersion? {
        val dim = matrix.width
        val provisionalVersion = (dim - 17) / 4
        if (provisionalVersion < 7) {
            return QrVersionTable.forVersion(provisionalVersion)
        }

        // Top-right 3x6 version block
        var bits1 = 0
        for (j in 5 downTo 0) {
            for (i in dim - 9 downTo dim - 11) {
                bits1 = copyBit(matrix, i, j, bits1)
            }
        }
        decodeVersionInfoBits(bits1)?.let { v ->
            if (v.dimension == dim) return v
        }

        // Bottom-left 6x3 version block
        var bits2 = 0
        for (i in 5 downTo 0) {
            for (j in dim - 9 downTo dim - 11) {
                bits2 = copyBit(matrix, i, j, bits2)
            }
        }
        decodeVersionInfoBits(bits2)?.let { v ->
            if (v.dimension == dim) return v
        }

        return null
    }

    private fun readCodewords(matrix: QrBitMatrix, version: QrVersion, mask: Int): ByteArray? {
        val dim = version.dimension
        val functionPattern = version.buildFunctionPattern()
        val result = ByteArray(version.totalCodewords)

        var readingUp = true
        var resultOffset = 0
        var currentByte = 0
        var bitsRead = 0

        var j = dim - 1
        while (j > 0) {
            if (j == 6) {
                j-- // Skip vertical timing pattern column
            }
            for (count in 0 until dim) {
                val i = if (readingUp) dim - 1 - count else count
                for (col in 0 until 2) {
                    val x = j - col
                    if (!functionPattern.get(x, i)) {
                        bitsRead++
                        currentByte = currentByte shl 1
                        val bit = matrix.get(x, i) xor isMasked(mask, i, x)
                        if (bit) {
                            currentByte = currentByte or 1
                        }
                        if (bitsRead == 8) {
                            if (resultOffset >= result.size) return null
                            result[resultOffset++] = currentByte.toByte()
                            bitsRead = 0
                            currentByte = 0
                        }
                    }
                }
            }
            readingUp = !readingUp
            j -= 2
        }
        return if (resultOffset == version.totalCodewords) result else null
    }

    private fun correctAndExtractDataBytes(
        rawCodewords: ByteArray,
        version: QrVersion,
        ecLevel: QrErrorCorrectionLevel,
    ): ByteArray? {
        val ecBlocks = version.ecBlocksFor(ecLevel)
        if (rawCodewords.size != ecBlocks.totalCodewords) return null

        val numBlocks = ecBlocks.numBlocks
        val blockDataLengths = IntArray(numBlocks)
        val blockBuffers = Array(numBlocks) { IntArray(0) }
        var blockIdx = 0
        for (group in ecBlocks.groups) {
            for (c in 0 until group.count) {
                blockDataLengths[blockIdx] = group.dataCodewords
                blockBuffers[blockIdx] = IntArray(group.dataCodewords + ecBlocks.ecCodewordsPerBlock)
                blockIdx++
            }
        }

        val shorterDataLen = blockDataLengths[0]
        var longerStart = numBlocks - 1
        while (longerStart >= 0 && blockDataLengths[longerStart] != shorterDataLen) {
            longerStart--
        }
        longerStart++

        var rawOffset = 0
        // Interleaved data codewords (common length)
        for (i in 0 until shorterDataLen) {
            for (b in 0 until numBlocks) {
                blockBuffers[b][i] = rawCodewords[rawOffset++].toInt() and 0xFF
            }
        }
        // Extra 1 data codeword for longer blocks
        for (b in longerStart until numBlocks) {
            blockBuffers[b][shorterDataLen] = rawCodewords[rawOffset++].toInt() and 0xFF
        }
        // Interleaved EC codewords
        val maxDataLen = blockDataLengths[numBlocks - 1]
        for (i in 0 until ecBlocks.ecCodewordsPerBlock) {
            for (b in 0 until numBlocks) {
                val destIdx = (if (b < longerStart) shorterDataLen else maxDataLen) + i
                blockBuffers[b][destIdx] = rawCodewords[rawOffset++].toInt() and 0xFF
            }
        }

        val result = ByteArray(ecBlocks.totalDataCodewords)
        var outOffset = 0
        for (b in 0 until numBlocks) {
            if (!QrReedSolomon.decode(blockBuffers[b], ecBlocks.ecCodewordsPerBlock)) {
                return null
            }
            val dataLen = blockDataLengths[b]
            for (i in 0 until dataLen) {
                result[outOffset++] = blockBuffers[b][i].toByte()
            }
        }
        return result
    }

    internal fun decodeBitStream(bytes: ByteArray, versionNumber: Int): String? {
        val bits = BitReader(bytes)
        val out = StringBuilder()
        var activeCharset: Charset? = null

        while (bits.available() >= 4) {
            val mode = bits.readBits(4)
            when (mode) {
                0x0 -> break // Terminator
                0x1 -> { // Numeric
                    val count = bits.readBits(charCountBits(mode, versionNumber))
                    if (count < 0 || !decodeNumeric(bits, out, count)) return null
                }
                0x2 -> { // Alphanumeric
                    val count = bits.readBits(charCountBits(mode, versionNumber))
                    if (count < 0 || !decodeAlphanumeric(bits, out, count)) return null
                }
                0x3 -> { // Structured Append (skip 16-bit header)
                    if (bits.available() < 16) return null
                    bits.readBits(16)
                }
                0x4 -> { // Byte
                    val count = bits.readBits(charCountBits(mode, versionNumber))
                    if (count < 0 || !decodeBytes(bits, out, count, activeCharset)) return null
                }
                0x5, 0x9 -> Unit // FNC1 first / second position
                0x7 -> { // ECI
                    val eciValue = parseEciValue(bits) ?: return null
                    activeCharset = charsetForEci(eciValue)
                }
                0x8 -> { // Kanji
                    val count = bits.readBits(charCountBits(mode, versionNumber))
                    if (count < 0 || !decodeKanji(bits, out, count)) return null
                }
                else -> return null
            }
        }
        return out.toString()
    }

    private fun decodeNumeric(bits: BitReader, out: StringBuilder, countIn: Int): Boolean {
        var remaining = countIn
        while (remaining >= 3) {
            if (bits.available() < 10) return false
            val v = bits.readBits(10)
            if (v >= 1000) return false
            out.append(('0'.code + v / 100).toChar())
            out.append(('0'.code + (v / 10) % 10).toChar())
            out.append(('0'.code + v % 10).toChar())
            remaining -= 3
        }
        if (remaining == 2) {
            if (bits.available() < 7) return false
            val v = bits.readBits(7)
            if (v >= 100) return false
            out.append(('0'.code + v / 10).toChar())
            out.append(('0'.code + v % 10).toChar())
        } else if (remaining == 1) {
            if (bits.available() < 4) return false
            val v = bits.readBits(4)
            if (v >= 10) return false
            out.append(('0'.code + v).toChar())
        }
        return true
    }

    private fun decodeAlphanumeric(bits: BitReader, out: StringBuilder, countIn: Int): Boolean {
        var remaining = countIn
        while (remaining >= 2) {
            if (bits.available() < 11) return false
            val v = bits.readBits(11)
            val c1 = v / 45
            val c2 = v % 45
            if (c1 >= ALPHANUMERIC_CHARS.length) return false
            out.append(ALPHANUMERIC_CHARS[c1])
            out.append(ALPHANUMERIC_CHARS[c2])
            remaining -= 2
        }
        if (remaining == 1) {
            if (bits.available() < 6) return false
            val v = bits.readBits(6)
            if (v >= ALPHANUMERIC_CHARS.length) return false
            out.append(ALPHANUMERIC_CHARS[v])
        }
        return true
    }

    private fun decodeBytes(
        bits: BitReader,
        out: StringBuilder,
        count: Int,
        activeCharset: Charset?,
    ): Boolean {
        if (bits.available() < count * 8) return false
        val raw = ByteArray(count) { bits.readBits(8).toByte() }
        val text = if (activeCharset != null) {
            String(raw, activeCharset)
        } else {
            decodeAutoUtf8OrLatin1(raw)
        }
        out.append(text)
        return true
    }

    private fun decodeKanji(bits: BitReader, out: StringBuilder, count: Int): Boolean {
        if (bits.available() < count * 13) return false
        val buffer = ByteArray(count * 2)
        var offset = 0
        for (i in 0 until count) {
            val twoBytes = bits.readBits(13)
            var assembled = ((twoBytes / 0x0C0) shl 8) or (twoBytes % 0x0C0)
            assembled += if (assembled < 0x01F00) 0x08140 else 0x0C140
            buffer[offset++] = (assembled ushr 8).toByte()
            buffer[offset++] = (assembled and 0xFF).toByte()
        }
        val sjis = runCatching { Charset.forName("Shift_JIS") }.getOrDefault(Charsets.UTF_8)
        out.append(String(buffer, sjis))
        return true
    }

    private fun decodeAutoUtf8OrLatin1(raw: ByteArray): String {
        val decoder = Charsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
        return runCatching {
            decoder.decode(ByteBuffer.wrap(raw)).toString()
        }.getOrElse {
            String(raw, Charsets.ISO_8859_1)
        }
    }

    private fun parseEciValue(bits: BitReader): Int? {
        if (bits.available() < 8) return null
        val first = bits.readBits(8)
        if ((first and 0x80) == 0) return first and 0x7F
        if ((first and 0xC0) == 0x80) {
            if (bits.available() < 8) return null
            val second = bits.readBits(8)
            return ((first and 0x3F) shl 8) or second
        }
        if ((first and 0xE0) == 0xC0) {
            if (bits.available() < 16) return null
            val rest = bits.readBits(16)
            return ((first and 0x1F) shl 16) or rest
        }
        return null
    }

    private fun charsetForEci(eciValue: Int): Charset {
        val name = when (eciValue) {
            0, 1, 2, 3 -> "ISO-8859-1"
            4 -> "ISO-8859-2"
            5 -> "ISO-8859-3"
            6 -> "ISO-8859-4"
            7 -> "ISO-8859-5"
            8 -> "ISO-8859-6"
            9 -> "ISO-8859-7"
            10 -> "ISO-8859-8"
            11 -> "ISO-8859-9"
            15 -> "ISO-8859-13"
            17 -> "ISO-8859-15"
            18 -> "ISO-8859-16"
            20 -> "Shift_JIS"
            21 -> "windows-1250"
            22 -> "windows-1251"
            23 -> "windows-1252"
            24 -> "windows-1256"
            25 -> "UTF-16BE"
            26 -> "UTF-8"
            27 -> "US-ASCII"
            28 -> "Big5"
            29 -> "GB18030"
            30 -> "EUC-KR"
            else -> "UTF-8"
        }
        return runCatching { Charset.forName(name) }.getOrDefault(Charsets.UTF_8)
    }

    private fun charCountBits(mode: Int, versionNumber: Int): Int {
        val tier = when {
            versionNumber <= 9 -> 0
            versionNumber <= 26 -> 1
            else -> 2
        }
        return when (mode) {
            0x1 -> intArrayOf(10, 12, 14)[tier]
            0x2 -> intArrayOf(9, 11, 13)[tier]
            0x4 -> intArrayOf(8, 16, 16)[tier]
            0x8 -> intArrayOf(8, 10, 12)[tier]
            else -> 0
        }
    }

    private fun isMasked(mask: Int, row: Int, col: Int): Boolean = when (mask) {
        0 -> ((row + col) and 1) == 0
        1 -> (row and 1) == 0
        2 -> col % 3 == 0
        3 -> (row + col) % 3 == 0
        4 -> (((row ushr 1) + (col / 3)) and 1) == 0
        5 -> ((row * col) and 1) + (row * col) % 3 == 0
        6 -> ((((row * col) and 1) + (row * col) % 3) and 1) == 0
        7 -> ((((row + col) and 1) + (row * col) % 3) and 1) == 0
        else -> false
    }

    private fun copyBit(matrix: QrBitMatrix, x: Int, y: Int, acc: Int): Int =
        if (matrix.get(x, y)) (acc shl 1) or 1 else acc shl 1

    private fun computeBch(data: Int, ecBits: Int, poly: Int): Int {
        var value = data shl ecBits
        val msbPoly = 31 - Integer.numberOfLeadingZeros(poly)
        while (value != 0 && (31 - Integer.numberOfLeadingZeros(value)) >= msbPoly) {
            val shift = (31 - Integer.numberOfLeadingZeros(value)) - msbPoly
            value = value xor (poly shl shift)
        }
        return (data shl ecBits) or value
    }

    private class BitReader(private val bytes: ByteArray) {
        private var byteOffset = 0
        private var bitOffset = 0

        fun available(): Int = 8 * (bytes.size - byteOffset) - bitOffset

        fun readBits(numBitsIn: Int): Int {
            if (numBitsIn <= 0 || numBitsIn > 32 || numBitsIn > available()) return -1
            var numBits = numBitsIn
            var result = 0

            if (bitOffset > 0) {
                val bitsLeft = 8 - bitOffset
                val toRead = if (numBits < bitsLeft) numBits else bitsLeft
                val bitsToNotRead = bitsLeft - toRead
                val mask = ((0xFF ushr (8 - toRead)) shl bitsToNotRead)
                result = ((bytes[byteOffset].toInt() and mask) ushr bitsToNotRead)
                numBits -= toRead
                bitOffset += toRead
                if (bitOffset == 8) {
                    bitOffset = 0
                    byteOffset++
                }
            }

            while (numBits >= 8) {
                result = (result shl 8) or (bytes[byteOffset].toInt() and 0xFF)
                byteOffset++
                numBits -= 8
            }

            if (numBits > 0) {
                val bitsToNotRead = 8 - numBits
                val mask = (0xFF ushr bitsToNotRead) shl bitsToNotRead
                result = (result shl numBits) or ((bytes[byteOffset].toInt() and mask) ushr bitsToNotRead)
                bitOffset += numBits
            }
            return result
        }
    }
}
