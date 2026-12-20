package si.goat.mobile.features.pairing.qr

/**
 * ISO/IEC 18004 QR Code error correction levels.
 *
 * [formatBits] holds the 2-bit format-info encoding (note: L=01, M=00, Q=11, H=10).
 * [tableIndex] indexes into [QrVersionTable] in standard order (L=0, M=1, Q=2, H=3).
 */
internal enum class QrErrorCorrectionLevel(
    val formatBits: Int,
    val tableIndex: Int,
) {
    L(formatBits = 0x01, tableIndex = 0),
    M(formatBits = 0x00, tableIndex = 1),
    Q(formatBits = 0x03, tableIndex = 2),
    H(formatBits = 0x02, tableIndex = 3),
    ;

    companion object {
        fun fromFormatBits(bits: Int): QrErrorCorrectionLevel = when (bits and 0x03) {
            0x01 -> L
            0x00 -> M
            0x03 -> Q
            0x02 -> H
            else -> M
        }
    }
}

internal data class QrEcBlockGroup(
    val count: Int,
    val dataCodewords: Int,
)

internal class QrEcBlocks(
    val ecCodewordsPerBlock: Int,
    val groups: List<QrEcBlockGroup>,
) {
    val numBlocks: Int = groups.sumOf { it.count }
    val totalDataCodewords: Int = groups.sumOf { it.count * it.dataCodewords }
    val totalCodewords: Int = totalDataCodewords + numBlocks * ecCodewordsPerBlock
}

internal class QrVersion(
    val versionNumber: Int,
    val alignmentPatternCenters: IntArray,
    private val ecBlocksByLevel: Array<QrEcBlocks>,
) {
    val dimension: Int = 17 + 4 * versionNumber
    val totalCodewords: Int = ecBlocksByLevel[0].totalCodewords

    fun ecBlocksFor(level: QrErrorCorrectionLevel): QrEcBlocks = ecBlocksByLevel[level.tableIndex]

    /**
     * Returns a [QrBitMatrix] marking every function-pattern module (finders + separators + format
     * info, alignment patterns, timing patterns, dark module, and version info for v7..40).
     */
    fun buildFunctionPattern(): QrBitMatrix {
        val dim = dimension
        val bitMatrix = QrBitMatrix(dim)

        // Top-left finder + separator + format info
        bitMatrix.setRegion(0, 0, 9, 9)
        // Top-right finder + separator + format info
        bitMatrix.setRegion(dim - 8, 0, 8, 9)
        // Bottom-left finder + separator + format info + dark module
        bitMatrix.setRegion(0, dim - 8, 9, 8)

        // Alignment patterns
        val maxIndex = alignmentPatternCenters.size
        for (xIdx in 0 until maxIndex) {
            val i = alignmentPatternCenters[xIdx] - 2
            for (yIdx in 0 until maxIndex) {
                if ((xIdx == 0 && (yIdx == 0 || yIdx == maxIndex - 1)) ||
                    (xIdx == maxIndex - 1 && yIdx == 0)
                ) {
                    continue
                }
                bitMatrix.setRegion(alignmentPatternCenters[yIdx] - 2, i, 5, 5)
            }
        }

        // Vertical and horizontal timing patterns
        bitMatrix.setRegion(6, 9, 1, dim - 17)
        bitMatrix.setRegion(9, 6, dim - 17, 1)

        // Version information blocks for versions 7..40
        if (versionNumber >= 7) {
            bitMatrix.setRegion(dim - 11, 0, 3, 6)
            bitMatrix.setRegion(0, dim - 11, 6, 3)
        }
        return bitMatrix
    }
}

/**
 * Complete ISO/IEC 18004 table of alignment pattern centers and Reed-Solomon EC blocks for
 * QR Code versions 1 through 40.
 */
internal object QrVersionTable {
    private val ALIGNMENT_CENTERS: Array<IntArray> = arrayOf(
        /* v01 */ intArrayOf(),
        /* v02 */ intArrayOf(6, 18),
        /* v03 */ intArrayOf(6, 22),
        /* v04 */ intArrayOf(6, 26),
        /* v05 */ intArrayOf(6, 30),
        /* v06 */ intArrayOf(6, 34),
        /* v07 */ intArrayOf(6, 22, 38),
        /* v08 */ intArrayOf(6, 24, 42),
        /* v09 */ intArrayOf(6, 26, 46),
        /* v10 */ intArrayOf(6, 28, 50),
        /* v11 */ intArrayOf(6, 30, 54),
        /* v12 */ intArrayOf(6, 32, 58),
        /* v13 */ intArrayOf(6, 34, 62),
        /* v14 */ intArrayOf(6, 26, 46, 66),
        /* v15 */ intArrayOf(6, 26, 48, 70),
        /* v16 */ intArrayOf(6, 26, 50, 74),
        /* v17 */ intArrayOf(6, 30, 54, 78),
        /* v18 */ intArrayOf(6, 30, 56, 82),
        /* v19 */ intArrayOf(6, 30, 58, 86),
        /* v20 */ intArrayOf(6, 34, 62, 90),
        /* v21 */ intArrayOf(6, 28, 50, 72, 94),
        /* v22 */ intArrayOf(6, 26, 50, 74, 98),
        /* v23 */ intArrayOf(6, 30, 54, 78, 102),
        /* v24 */ intArrayOf(6, 28, 54, 80, 106),
        /* v25 */ intArrayOf(6, 32, 58, 84, 110),
        /* v26 */ intArrayOf(6, 30, 58, 86, 114),
        /* v27 */ intArrayOf(6, 34, 62, 90, 118),
        /* v28 */ intArrayOf(6, 26, 50, 74, 98, 122),
        /* v29 */ intArrayOf(6, 30, 54, 78, 102, 126),
        /* v30 */ intArrayOf(6, 26, 52, 78, 104, 130),
        /* v31 */ intArrayOf(6, 30, 56, 82, 108, 134),
        /* v32 */ intArrayOf(6, 34, 60, 86, 112, 138),
        /* v33 */ intArrayOf(6, 30, 58, 86, 114, 142),
        /* v34 */ intArrayOf(6, 34, 62, 90, 118, 146),
        /* v35 */ intArrayOf(6, 30, 54, 78, 102, 126, 150),
        /* v36 */ intArrayOf(6, 24, 50, 76, 102, 128, 154),
        /* v37 */ intArrayOf(6, 28, 54, 80, 106, 132, 158),
        /* v38 */ intArrayOf(6, 32, 58, 84, 110, 136, 162),
        /* v39 */ intArrayOf(6, 26, 54, 82, 110, 138, 166),
        /* v40 */ intArrayOf(6, 30, 58, 86, 114, 142, 170),
    )

    // Each row encodes 4 EC levels (L, M, Q, H) x 5 ints:
    // (ecCodewordsPerBlock, group1Count, group1DataCodewords, group2Count, group2DataCodewords).
    private val EC_SPEC: Array<IntArray> = arrayOf(
        /* v01 */ intArrayOf(7, 1, 19, 0, 0, 10, 1, 16, 0, 0, 13, 1, 13, 0, 0, 17, 1, 9, 0, 0),
        /* v02 */ intArrayOf(10, 1, 34, 0, 0, 16, 1, 28, 0, 0, 22, 1, 22, 0, 0, 28, 1, 16, 0, 0),
        /* v03 */ intArrayOf(15, 1, 55, 0, 0, 26, 1, 44, 0, 0, 18, 2, 17, 0, 0, 22, 2, 13, 0, 0),
        /* v04 */ intArrayOf(20, 1, 80, 0, 0, 18, 2, 32, 0, 0, 26, 2, 24, 0, 0, 16, 4, 9, 0, 0),
        /* v05 */ intArrayOf(26, 1, 108, 0, 0, 24, 2, 43, 0, 0, 18, 2, 15, 2, 16, 22, 2, 11, 2, 12),
        /* v06 */ intArrayOf(18, 2, 68, 0, 0, 16, 4, 27, 0, 0, 24, 4, 19, 0, 0, 28, 4, 15, 0, 0),
        /* v07 */ intArrayOf(20, 2, 78, 0, 0, 18, 4, 31, 0, 0, 18, 2, 14, 4, 15, 26, 4, 13, 1, 14),
        /* v08 */ intArrayOf(24, 2, 97, 0, 0, 22, 2, 38, 2, 39, 22, 4, 18, 2, 19, 26, 4, 14, 2, 15),
        /* v09 */ intArrayOf(30, 2, 116, 0, 0, 22, 3, 36, 2, 37, 20, 4, 16, 4, 17, 24, 4, 12, 4, 13),
        /* v10 */ intArrayOf(18, 2, 68, 2, 69, 26, 4, 43, 1, 44, 24, 6, 19, 2, 20, 28, 6, 15, 2, 16),
        /* v11 */ intArrayOf(20, 4, 81, 0, 0, 30, 1, 50, 4, 51, 28, 4, 22, 4, 23, 24, 3, 12, 8, 13),
        /* v12 */ intArrayOf(24, 2, 92, 2, 93, 22, 6, 36, 2, 37, 26, 4, 20, 6, 21, 28, 7, 14, 4, 15),
        /* v13 */ intArrayOf(26, 4, 107, 0, 0, 22, 8, 37, 1, 38, 24, 8, 20, 4, 21, 22, 12, 11, 4, 12),
        /* v14 */ intArrayOf(30, 3, 115, 1, 116, 24, 4, 40, 5, 41, 20, 11, 16, 5, 17, 24, 11, 12, 5, 13),
        /* v15 */ intArrayOf(22, 5, 87, 1, 88, 24, 5, 41, 5, 42, 30, 5, 24, 7, 25, 24, 11, 12, 7, 13),
        /* v16 */ intArrayOf(24, 5, 98, 1, 99, 28, 7, 45, 3, 46, 24, 15, 19, 2, 20, 30, 3, 15, 13, 16),
        /* v17 */ intArrayOf(28, 1, 107, 5, 108, 28, 10, 46, 1, 47, 28, 1, 22, 15, 23, 28, 2, 14, 17, 15),
        /* v18 */ intArrayOf(30, 5, 120, 1, 121, 26, 9, 43, 4, 44, 28, 17, 22, 1, 23, 28, 2, 14, 19, 15),
        /* v19 */ intArrayOf(28, 3, 113, 4, 114, 26, 3, 44, 11, 45, 26, 17, 21, 4, 22, 26, 9, 13, 16, 14),
        /* v20 */ intArrayOf(28, 3, 107, 5, 108, 26, 3, 41, 13, 42, 30, 15, 24, 5, 25, 28, 15, 15, 10, 16),
        /* v21 */ intArrayOf(28, 4, 116, 4, 117, 26, 17, 42, 0, 0, 28, 17, 22, 6, 23, 30, 19, 16, 6, 17),
        /* v22 */ intArrayOf(28, 2, 111, 7, 112, 28, 17, 46, 0, 0, 30, 7, 24, 16, 25, 24, 34, 13, 0, 0),
        /* v23 */ intArrayOf(30, 4, 121, 5, 122, 28, 4, 47, 14, 48, 30, 11, 24, 14, 25, 30, 16, 15, 14, 16),
        /* v24 */ intArrayOf(30, 6, 117, 4, 118, 28, 6, 45, 14, 46, 30, 11, 24, 16, 25, 30, 30, 16, 2, 17),
        /* v25 */ intArrayOf(26, 8, 106, 4, 107, 28, 8, 47, 13, 48, 30, 7, 24, 22, 25, 30, 22, 15, 13, 16),
        /* v26 */ intArrayOf(28, 10, 114, 2, 115, 28, 19, 46, 4, 47, 28, 28, 22, 6, 23, 30, 33, 16, 4, 17),
        /* v27 */ intArrayOf(30, 8, 122, 4, 123, 28, 22, 45, 3, 46, 30, 8, 23, 26, 24, 30, 12, 15, 28, 16),
        /* v28 */ intArrayOf(30, 3, 117, 10, 118, 28, 3, 45, 23, 46, 30, 4, 24, 31, 25, 30, 11, 15, 31, 16),
        /* v29 */ intArrayOf(30, 7, 116, 7, 117, 28, 21, 45, 7, 46, 30, 1, 23, 37, 24, 30, 19, 15, 26, 16),
        /* v30 */ intArrayOf(30, 5, 115, 10, 116, 28, 19, 47, 10, 48, 30, 15, 24, 25, 25, 30, 23, 15, 25, 16),
        /* v31 */ intArrayOf(30, 13, 115, 3, 116, 28, 2, 46, 29, 47, 30, 42, 24, 1, 25, 30, 23, 15, 28, 16),
        /* v32 */ intArrayOf(30, 17, 115, 0, 0, 28, 10, 46, 23, 47, 30, 10, 24, 35, 25, 30, 19, 15, 35, 16),
        /* v33 */ intArrayOf(30, 17, 115, 1, 116, 28, 14, 46, 21, 47, 30, 29, 24, 19, 25, 30, 11, 15, 46, 16),
        /* v34 */ intArrayOf(30, 13, 115, 6, 116, 28, 14, 46, 23, 47, 30, 44, 24, 7, 25, 30, 59, 16, 1, 17),
        /* v35 */ intArrayOf(30, 12, 121, 7, 122, 28, 12, 47, 26, 48, 30, 39, 24, 14, 25, 30, 22, 15, 41, 16),
        /* v36 */ intArrayOf(30, 6, 121, 14, 122, 28, 6, 47, 34, 48, 30, 46, 24, 10, 25, 30, 2, 15, 64, 16),
        /* v37 */ intArrayOf(30, 17, 122, 4, 123, 28, 29, 46, 14, 47, 30, 49, 24, 10, 25, 30, 24, 15, 46, 16),
        /* v38 */ intArrayOf(30, 4, 122, 18, 123, 28, 13, 46, 32, 47, 30, 48, 24, 14, 25, 30, 42, 15, 32, 16),
        /* v39 */ intArrayOf(30, 20, 117, 4, 118, 28, 40, 47, 7, 48, 30, 43, 24, 22, 25, 30, 10, 15, 67, 16),
        /* v40 */ intArrayOf(30, 19, 118, 6, 119, 28, 18, 47, 31, 48, 30, 34, 24, 34, 25, 30, 20, 15, 61, 16),
    )

    private val VERSIONS: Array<QrVersion> = Array(40) { idx ->
        val versionNumber = idx + 1
        val spec = EC_SPEC[idx]
        val ecBlocks = Array(4) { levelIdx ->
            val base = levelIdx * 5
            val ecPerBlock = spec[base]
            val c1 = spec[base + 1]
            val d1 = spec[base + 2]
            val c2 = spec[base + 3]
            val d2 = spec[base + 4]
            val groups = if (c2 > 0) {
                listOf(QrEcBlockGroup(c1, d1), QrEcBlockGroup(c2, d2))
            } else {
                listOf(QrEcBlockGroup(c1, d1))
            }
            QrEcBlocks(ecPerBlock, groups)
        }
        QrVersion(versionNumber, ALIGNMENT_CENTERS[idx], ecBlocks)
    }

    fun forVersion(versionNumber: Int): QrVersion? {
        if (versionNumber !in 1..40) return null
        return VERSIONS[versionNumber - 1]
    }

    fun forDimension(dimension: Int): QrVersion? {
        if (dimension < 21 || dimension > 177 || (dimension and 3) != 1) return null
        return forVersion((dimension - 17) / 4)
    }
}
