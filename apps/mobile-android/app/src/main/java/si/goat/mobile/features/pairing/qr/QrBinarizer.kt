package si.goat.mobile.features.pairing.qr

/**
 * Fast luma binarizers producing a [QrBitMatrix] where `true` = dark module and `false` = light.
 *
 * Uses a local block-adaptive hybrid binarizer (8x8 blocks with 5x5 neighborhood smoothing via
 * integral images) as primary, plus a global Otsu histogram binarizer as fallback for very large
 * close-up modules or low-contrast frames.
 */
internal object QrBinarizer {
    private const val BLOCK_SIZE_POWER = 3 // 8x8 blocks
    private const val BLOCK_SIZE = 1 shl BLOCK_SIZE_POWER
    private const val BLOCK_SIZE_MASK = BLOCK_SIZE - 1
    private const val MIN_DYNAMIC_RANGE = 24
    private const val MINIMUM_DIMENSION = BLOCK_SIZE * 5 // 40px

    /**
     * Local adaptive hybrid binarization suitable for uneven lighting, camera noise, blur,
     * and cluttered backgrounds.
     */
    fun binarizeLocal(
        luma: ByteArray,
        width: Int,
        height: Int,
        rowStride: Int,
    ): QrBitMatrix {
        if (width < MINIMUM_DIMENSION || height < MINIMUM_DIMENSION) {
            return binarizeGlobal(luma, width, height, rowStride)
        }

        val subWidth = (width + BLOCK_SIZE_MASK) ushr BLOCK_SIZE_POWER
        val subHeight = (height + BLOCK_SIZE_MASK) ushr BLOCK_SIZE_POWER
        val blackPoints = calculateBlackPoints(luma, subWidth, subHeight, width, height, rowStride)
        return thresholdFromBlackPoints(luma, subWidth, subHeight, width, height, rowStride, blackPoints)
    }

    /**
     * Global Otsu threshold binarization using a single 256-bin histogram pass.
     */
    fun binarizeGlobal(
        luma: ByteArray,
        width: Int,
        height: Int,
        rowStride: Int,
    ): QrBitMatrix {
        val histogram = IntArray(256)
        var rowOffset = 0
        for (y in 0 until height) {
            var idx = rowOffset
            val end = rowOffset + width
            while (idx < end) {
                histogram[luma[idx].toInt() and 0xFF]++
                idx++
            }
            rowOffset += rowStride
        }

        val threshold = computeOtsuThreshold(histogram, width * height)
        val matrix = QrBitMatrix(width, height)
        val bits = matrix.bits
        val bitRowSize = matrix.rowSize

        rowOffset = 0
        var bitRowOffset = 0
        for (y in 0 until height) {
            var x = 0
            while (x < width) {
                val endX = (x + 32).coerceAtMost(width)
                var word = 0
                var bit = 1
                var idx = rowOffset + x
                var cx = x
                while (cx < endX) {
                    if ((luma[idx].toInt() and 0xFF) <= threshold) {
                        word = word or bit
                    }
                    bit = bit shl 1
                    idx++
                    cx++
                }
                bits[bitRowOffset + (x ushr 5)] = word
                x += 32
            }
            rowOffset += rowStride
            bitRowOffset += bitRowSize
        }
        return matrix
    }

    private fun calculateBlackPoints(
        luma: ByteArray,
        subWidth: Int,
        subHeight: Int,
        width: Int,
        height: Int,
        rowStride: Int,
    ): IntArray {
        val maxYOffset = height - BLOCK_SIZE
        val maxXOffset = width - BLOCK_SIZE
        val blackPoints = IntArray(subWidth * subHeight)

        for (y in 0 until subHeight) {
            var yOffset = y shl BLOCK_SIZE_POWER
            if (yOffset > maxYOffset) yOffset = maxYOffset
            val blockRow = y * subWidth

            for (x in 0 until subWidth) {
                var xOffset = x shl BLOCK_SIZE_POWER
                if (xOffset > maxXOffset) xOffset = maxXOffset

                var sum = 0
                var min = 0xFF
                var max = 0
                var offset = yOffset * rowStride + xOffset
                var yy = 0
                while (yy < BLOCK_SIZE) {
                    var xx = 0
                    while (xx < BLOCK_SIZE) {
                        val pixel = luma[offset + xx].toInt() and 0xFF
                        sum += pixel
                        if (pixel < min) min = pixel
                        if (pixel > max) max = pixel
                        xx++
                    }
                    // Short-circuit when dynamic range already exceeds threshold: just sum remaining rows.
                    if (max - min > MIN_DYNAMIC_RANGE) {
                        yy++
                        offset += rowStride
                        while (yy < BLOCK_SIZE) {
                            var xx2 = 0
                            while (xx2 < BLOCK_SIZE) {
                                sum += luma[offset + xx2].toInt() and 0xFF
                                xx2++
                            }
                            yy++
                            offset += rowStride
                        }
                        break
                    }
                    yy++
                    offset += rowStride
                }

                var average = sum ushr (BLOCK_SIZE_POWER * 2)
                if (max - min <= MIN_DYNAMIC_RANGE) {
                    average = min ushr 1
                    if (y > 0 && x > 0) {
                        val avgNeighbor = (
                            blackPoints[blockRow - subWidth + x] +
                                2 * blackPoints[blockRow + x - 1] +
                                blackPoints[blockRow - subWidth + x - 1]
                            ) ushr 2
                        if (min < avgNeighbor) {
                            average = avgNeighbor
                        }
                    }
                }
                blackPoints[blockRow + x] = average
            }
        }
        return blackPoints
    }

    private fun thresholdFromBlackPoints(
        luma: ByteArray,
        subWidth: Int,
        subHeight: Int,
        width: Int,
        height: Int,
        rowStride: Int,
        blackPoints: IntArray,
    ): QrBitMatrix {
        // 2D prefix sums over blackPoints for O(1) 5x5 neighborhood averaging.
        val stride = subWidth + 1
        val prefix = IntArray((subHeight + 1) * stride)
        for (y in 0 until subHeight) {
            val srcRow = y * subWidth
            val curRow = (y + 1) * stride
            val prevRow = y * stride
            var rowSum = 0
            for (x in 0 until subWidth) {
                rowSum += blackPoints[srcRow + x]
                prefix[curRow + x + 1] = prefix[prevRow + x + 1] + rowSum
            }
        }

        val matrix = QrBitMatrix(width, height)
        val bits = matrix.bits
        val bitRowSize = matrix.rowSize
        val maxYOffset = height - BLOCK_SIZE
        val maxXOffset = width - BLOCK_SIZE
        val maxTop = subHeight - 3
        val maxLeft = subWidth - 3

        for (y in 0 until subHeight) {
            var yOffset = y shl BLOCK_SIZE_POWER
            if (yOffset > maxYOffset) yOffset = maxYOffset
            val top = y.coerceIn(2, maxTop)
            val r0 = (top - 2) * stride
            val r1 = (top + 3) * stride

            for (x in 0 until subWidth) {
                var xOffset = x shl BLOCK_SIZE_POWER
                if (xOffset > maxXOffset) xOffset = maxXOffset
                val left = x.coerceIn(2, maxLeft)
                val c0 = left - 2
                val c1 = left + 3

                val sum5x5 = prefix[r1 + c1] - prefix[r0 + c1] - prefix[r1 + c0] + prefix[r0 + c0]
                val threshold = sum5x5 / 25

                // Threshold 8x8 block directly into packed bit matrix.
                var py = 0
                while (py < BLOCK_SIZE) {
                    val imgY = yOffset + py
                    val lumaRow = imgY * rowStride + xOffset
                    val bitRow = imgY * bitRowSize
                    var px = 0
                    while (px < BLOCK_SIZE) {
                        val imgX = xOffset + px
                        val mask = 1 shl (imgX and 31)
                        val wordIdx = bitRow + (imgX ushr 5)
                        if ((luma[lumaRow + px].toInt() and 0xFF) <= threshold) {
                            bits[wordIdx] = bits[wordIdx] or mask
                        } else {
                            bits[wordIdx] = bits[wordIdx] and mask.inv()
                        }
                        px++
                    }
                    py++
                }
            }
        }
        return matrix
    }

    private fun computeOtsuThreshold(histogram: IntArray, totalPixels: Int): Int {
        var totalSum = 0L
        for (i in 0..255) {
            totalSum += i.toLong() * histogram[i]
        }
        var sumB = 0L
        var weightB = 0L
        var maxVariance = -1.0
        var bestThreshold = 127

        for (t in 0..255) {
            weightB += histogram[t]
            if (weightB == 0L) continue
            val weightF = totalPixels - weightB
            if (weightF == 0L) break
            sumB += t.toLong() * histogram[t]
            val meanB = sumB.toDouble() / weightB
            val meanF = (totalSum - sumB).toDouble() / weightF
            val diff = meanB - meanF
            val variance = weightB.toDouble() * weightF.toDouble() * diff * diff
            if (variance > maxVariance) {
                maxVariance = variance
                bestThreshold = t
            }
        }
        return bestThreshold
    }
}
