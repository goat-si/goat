package si.goat.mobile.features.pairing.qr

import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * 2D projective (perspective) transformation mapping QR grid coordinates to image coordinates.
 */
internal class QrPerspectiveTransform(
    private val a11: Float,
    private val a21: Float,
    private val a31: Float,
    private val a12: Float,
    private val a22: Float,
    private val a32: Float,
    private val a13: Float,
    private val a23: Float,
    private val a33: Float,
) {
    fun transformPoints(points: FloatArray) {
        var i = 0
        val max = points.size
        while (i < max) {
            val x = points[i]
            val y = points[i + 1]
            val denom = a13 * x + a23 * y + a33
            points[i] = (a11 * x + a21 * y + a31) / denom
            points[i + 1] = (a12 * x + a22 * y + a32) / denom
            i += 2
        }
    }

    private fun buildAdjoint(): QrPerspectiveTransform = QrPerspectiveTransform(
        a22 * a33 - a32 * a23,
        a31 * a23 - a21 * a33,
        a21 * a32 - a31 * a22,
        a32 * a13 - a12 * a33,
        a11 * a33 - a31 * a13,
        a31 * a12 - a11 * a32,
        a12 * a23 - a22 * a13,
        a21 * a13 - a11 * a23,
        a11 * a22 - a21 * a12,
    )

    private fun times(o: QrPerspectiveTransform): QrPerspectiveTransform = QrPerspectiveTransform(
        a11 * o.a11 + a21 * o.a12 + a31 * o.a13,
        a11 * o.a21 + a21 * o.a22 + a31 * o.a23,
        a11 * o.a31 + a21 * o.a32 + a31 * o.a33,
        a12 * o.a11 + a22 * o.a12 + a32 * o.a13,
        a12 * o.a21 + a22 * o.a22 + a32 * o.a23,
        a12 * o.a31 + a22 * o.a32 + a32 * o.a33,
        a13 * o.a11 + a23 * o.a12 + a33 * o.a13,
        a13 * o.a21 + a23 * o.a22 + a33 * o.a23,
        a13 * o.a31 + a23 * o.a32 + a33 * o.a33,
    )

    companion object {
        fun quadrilateralToQuadrilateral(
            x0: Float, y0: Float,
            x1: Float, y1: Float,
            x2: Float, y2: Float,
            x3: Float, y3: Float,
            x0p: Float, y0p: Float,
            x1p: Float, y1p: Float,
            x2p: Float, y2p: Float,
            x3p: Float, y3p: Float,
        ): QrPerspectiveTransform {
            val qToS = quadrilateralToSquare(x0, y0, x1, y1, x2, y2, x3, y3)
            val sToQ = squareToQuadrilateral(x0p, y0p, x1p, y1p, x2p, y2p, x3p, y3p)
            return sToQ.times(qToS)
        }

        private fun squareToQuadrilateral(
            x0: Float, y0: Float,
            x1: Float, y1: Float,
            x2: Float, y2: Float,
            x3: Float, y3: Float,
        ): QrPerspectiveTransform {
            val dx3 = x0 - x1 + x2 - x3
            val dy3 = y0 - y1 + y2 - y3
            if (dx3 == 0.0f && dy3 == 0.0f) {
                return QrPerspectiveTransform(
                    x1 - x0, x3 - x0, x0,
                    y1 - y0, y3 - y0, y0,
                    0.0f, 0.0f, 1.0f,
                )
            }
            val dx1 = x1 - x2
            val dx2 = x3 - x2
            val dy1 = y1 - y2
            val dy2 = y3 - y2
            val denominator = dx1 * dy2 - dx2 * dy1
            if (abs(denominator) < 1e-6f) {
                return QrPerspectiveTransform(
                    x1 - x0, x3 - x0, x0,
                    y1 - y0, y3 - y0, y0,
                    0.0f, 0.0f, 1.0f,
                )
            }
            val a13 = (dx3 * dy2 - dx2 * dy3) / denominator
            val a23 = (dx1 * dy3 - dx3 * dy1) / denominator
            return QrPerspectiveTransform(
                x1 - x0 + a13 * x1, x3 - x0 + a23 * x3, x0,
                y1 - y0 + a13 * y1, y3 - y0 + a23 * y3, y0,
                a13, a23, 1.0f,
            )
        }

        private fun quadrilateralToSquare(
            x0: Float, y0: Float,
            x1: Float, y1: Float,
            x2: Float, y2: Float,
            x3: Float, y3: Float,
        ): QrPerspectiveTransform = squareToQuadrilateral(x0, y0, x1, y1, x2, y2, x3, y3).buildAdjoint()
    }
}

internal data class QrAlignmentPattern(
    val x: Float,
    val y: Float,
    val estimatedModuleSize: Float,
)

/**
 * Estimates QR dimension, locates the bottom-right alignment pattern (for version >= 2), builds
 * the perspective transform, and samples the normalized `dimension x dimension` module grid.
 */
internal class QrDetector(
    private val image: QrBitMatrix,
) {
    /**
     * Generates candidate sampled module matrices for a finder triplet (alignment-corrected first,
     * with extrapolated fallback and +/-1 version fallback when module-size estimation is close).
     */
    fun sampleCandidateGrids(triplet: QrFinderTriplet): List<QrBitMatrix> {
        val topLeft = triplet.topLeft
        val topRight = triplet.topRight
        val bottomLeft = triplet.bottomLeft

        val moduleSize = calculateModuleSize(topLeft, topRight, bottomLeft)
        if (moduleSize < 1.0f) return emptyList()

        val rawDimension = computeRawDimension(topLeft, topRight, bottomLeft, moduleSize)
        val candidateDimensions = buildCandidateDimensions(rawDimension)
        if (candidateDimensions.isEmpty()) return emptyList()

        val results = ArrayList<QrBitMatrix>(4)
        for (dimension in candidateDimensions) {
            val version = QrVersionTable.forDimension(dimension) ?: continue
            val modulesBetweenFPCenters = dimension - 7

            var alignment: QrAlignmentPattern? = null
            if (version.alignmentPatternCenters.isNotEmpty()) {
                val bottomRightX = topRight.x - topLeft.x + bottomLeft.x
                val bottomRightY = topRight.y - topLeft.y + bottomLeft.y
                val correctionToTopLeft = 1.0f - 3.0f / modulesBetweenFPCenters.toFloat()
                val estAlignmentX = (topLeft.x + correctionToTopLeft * (bottomRightX - topLeft.x)).toInt()
                val estAlignmentY = (topLeft.y + correctionToTopLeft * (bottomRightY - topLeft.y)).toInt()

                var allowance = 4
                while (allowance <= 16 && alignment == null) {
                    alignment = findAlignmentInRegion(moduleSize, estAlignmentX, estAlignmentY, allowance.toFloat())
                    allowance = allowance shl 1
                }
            }

            if (alignment != null) {
                val transform = createTransform(topLeft, topRight, bottomLeft, alignment, dimension)
                sampleGrid(transform, dimension)?.let { results.add(it) }
            }
            // Also include extrapolated-corner transform in case alignment was missed or false-positive.
            val fallbackTransform = createTransform(topLeft, topRight, bottomLeft, null, dimension)
            sampleGrid(fallbackTransform, dimension)?.let { results.add(it) }
        }
        return results
    }

    private fun createTransform(
        topLeft: QrFinderPattern,
        topRight: QrFinderPattern,
        bottomLeft: QrFinderPattern,
        alignmentPattern: QrAlignmentPattern?,
        dimension: Int,
    ): QrPerspectiveTransform {
        val dimMinusThree = dimension.toFloat() - 3.5f
        val bottomRightX: Float
        val bottomRightY: Float
        val sourceBottomRightX: Float
        val sourceBottomRightY: Float
        if (alignmentPattern != null) {
            bottomRightX = alignmentPattern.x
            bottomRightY = alignmentPattern.y
            sourceBottomRightX = dimMinusThree - 3.0f
            sourceBottomRightY = sourceBottomRightX
        } else {
            bottomRightX = topRight.x - topLeft.x + bottomLeft.x
            bottomRightY = topRight.y - topLeft.y + bottomLeft.y
            sourceBottomRightX = dimMinusThree
            sourceBottomRightY = dimMinusThree
        }
        return QrPerspectiveTransform.quadrilateralToQuadrilateral(
            3.5f, 3.5f,
            dimMinusThree, 3.5f,
            sourceBottomRightX, sourceBottomRightY,
            3.5f, dimMinusThree,
            topLeft.x, topLeft.y,
            topRight.x, topRight.y,
            bottomRightX, bottomRightY,
            bottomLeft.x, bottomLeft.y,
        )
    }

    private fun sampleGrid(transform: QrPerspectiveTransform, dimension: Int): QrBitMatrix? {
        val bits = QrBitMatrix(dimension)
        val points = FloatArray(2 * dimension)
        for (y in 0 until dimension) {
            val iValue = y.toFloat() + 0.5f
            var x = 0
            while (x < points.size) {
                points[x] = (x ushr 1).toFloat() + 0.5f
                points[x + 1] = iValue
                x += 2
            }
            transform.transformPoints(points)
            if (!checkAndNudgePoints(points)) return null
            var col = 0
            while (col < dimension) {
                val imgX = points[col shl 1].toInt()
                val imgY = points[(col shl 1) + 1].toInt()
                if (imgX in 0 until image.width && imgY in 0 until image.height) {
                    if (image.get(imgX, imgY)) {
                        bits.set(col, y)
                    }
                } else {
                    return null
                }
                col++
            }
        }
        return bits
    }

    private fun checkAndNudgePoints(points: FloatArray): Boolean {
        val width = image.width
        val height = image.height
        var nudged = true
        var offset = 0
        while (offset < points.size && nudged) {
            val x = points[offset].toInt()
            val y = points[offset + 1].toInt()
            if (x < -1 || x > width || y < -1 || y > height) return false
            nudged = false
            if (x == -1) {
                points[offset] = 0.0f
                nudged = true
            } else if (x == width) {
                points[offset] = (width - 1).toFloat()
                nudged = true
            }
            if (y == -1) {
                points[offset + 1] = 0.0f
                nudged = true
            } else if (y == height) {
                points[offset + 1] = (height - 1).toFloat()
                nudged = true
            }
            offset += 2
        }

        nudged = true
        offset = points.size - 2
        while (offset >= 0 && nudged) {
            val x = points[offset].toInt()
            val y = points[offset + 1].toInt()
            if (x < -1 || x > width || y < -1 || y > height) return false
            nudged = false
            if (x == -1) {
                points[offset] = 0.0f
                nudged = true
            } else if (x == width) {
                points[offset] = (width - 1).toFloat()
                nudged = true
            }
            if (y == -1) {
                points[offset + 1] = 0.0f
                nudged = true
            } else if (y == height) {
                points[offset + 1] = (height - 1).toFloat()
                nudged = true
            }
            offset -= 2
        }
        return true
    }

    private fun calculateModuleSize(
        topLeft: QrFinderPattern,
        topRight: QrFinderPattern,
        bottomLeft: QrFinderPattern,
    ): Float {
        val m1 = calculateModuleSizeOneWay(topLeft, topRight)
        val m2 = calculateModuleSizeOneWay(topLeft, bottomLeft)
        val measured = (m1 + m2) / 2.0f
        if (measured >= 1.0f) return measured
        return (topLeft.estimatedModuleSize + topRight.estimatedModuleSize + bottomLeft.estimatedModuleSize) / 3.0f
    }

    private fun calculateModuleSizeOneWay(pattern: QrFinderPattern, otherPattern: QrFinderPattern): Float {
        val size1 = sizeOfBlackWhiteBlackRunBothWays(
            pattern.x.toInt(), pattern.y.toInt(),
            otherPattern.x.toInt(), otherPattern.y.toInt(),
        )
        val size2 = sizeOfBlackWhiteBlackRunBothWays(
            otherPattern.x.toInt(), otherPattern.y.toInt(),
            pattern.x.toInt(), pattern.y.toInt(),
        )
        if (size1.isNaN()) return size2 / 7.0f
        if (size2.isNaN()) return size1 / 7.0f
        return (size1 + size2) / 14.0f
    }

    private fun sizeOfBlackWhiteBlackRunBothWays(fromX: Int, fromY: Int, toX: Int, toY: Int): Float {
        var result = sizeOfBlackWhiteBlackRun(fromX, fromY, toX, toY)
        var scale = 1.0f
        var otherToX = fromX - (toX - fromX)
        if (otherToX < 0) {
            scale = fromX.toFloat() / (fromX - otherToX).toFloat()
            otherToX = 0
        } else if (otherToX >= image.width) {
            scale = (image.width - 1 - fromX).toFloat() / (otherToX - fromX).toFloat()
            otherToX = image.width - 1
        }
        var otherToY = (fromY - (toY - fromY) * scale).toInt()
        scale = 1.0f
        if (otherToY < 0) {
            scale = fromY.toFloat() / (fromY - otherToY).toFloat()
            otherToY = 0
        } else if (otherToY >= image.height) {
            scale = (image.height - 1 - fromY).toFloat() / (otherToY - fromY).toFloat()
            otherToY = image.height - 1
        }
        otherToX = (fromX + (otherToX - fromX) * scale).toInt()
        result += sizeOfBlackWhiteBlackRun(fromX, fromY, otherToX, otherToY)
        return result - 1.0f
    }

    /** Bresenham line walk counting center-black -> white -> outer-black run length. */
    private fun sizeOfBlackWhiteBlackRun(fromXIn: Int, fromYIn: Int, toXIn: Int, toYIn: Int): Float {
        val steep = abs(toYIn - fromYIn) > abs(toXIn - fromXIn)
        val fromX = if (steep) fromYIn else fromXIn
        val fromY = if (steep) fromXIn else fromYIn
        val toX = if (steep) toYIn else toXIn
        val toY = if (steep) toXIn else toYIn

        val dx = abs(toX - fromX)
        val dy = abs(toY - fromY)
        var error = -dx / 2
        val xStep = if (fromX < toX) 1 else -1
        val yStep = if (fromY < toY) 1 else -1

        var state = 0
        val xLimit = toX + xStep
        var x = fromX
        var y = fromY
        while (x != xLimit) {
            val realX = if (steep) y else x
            val realY = if (steep) x else y
            if ((state == 1) == image.getSafe(realX, realY)) {
                if (state == 2) {
                    return hypot((x - fromX).toDouble(), (y - fromY).toDouble()).toFloat()
                }
                state++
            }
            error += dy
            if (error > 0) {
                if (y == toY) break
                y += yStep
                error -= dx
            }
            x += xStep
        }
        return if (state == 2) {
            hypot((toX + xStep - fromX).toDouble(), (toY - fromY).toDouble()).toFloat()
        } else {
            Float.NaN
        }
    }

    private fun computeRawDimension(
        topLeft: QrFinderPattern,
        topRight: QrFinderPattern,
        bottomLeft: QrFinderPattern,
        moduleSize: Float,
    ): Int {
        val tltr = (QrFinderPatternFinder.distance(topLeft, topRight) / moduleSize).roundToInt()
        val tlbl = (QrFinderPatternFinder.distance(topLeft, bottomLeft) / moduleSize).roundToInt()
        return ((tltr + tlbl) ushr 1) + 7
    }

    private fun buildCandidateDimensions(rawDim: Int): List<Int> {
        val primary = when (rawDim and 3) {
            0 -> rawDim + 1
            1 -> rawDim
            2 -> rawDim - 1
            else -> rawDim - 2
        }
        val candidates = ArrayList<Int>(3)
        if (primary in 21..177) candidates.add(primary)
        if ((rawDim and 3) == 3 && primary + 4 in 21..177) {
            candidates.add(primary + 4)
        } else {
            if (primary + 4 in 21..177) candidates.add(primary + 4)
            if (primary - 4 in 21..177) candidates.add(primary - 4)
        }
        return candidates
    }

    private fun findAlignmentInRegion(
        moduleSize: Float,
        estAlignmentX: Int,
        estAlignmentY: Int,
        allowanceFactor: Float,
    ): QrAlignmentPattern? {
        val allowance = (allowanceFactor * moduleSize).toInt()
        val leftX = max(0, estAlignmentX - allowance)
        val rightX = min(image.width - 1, estAlignmentX + allowance)
        if (rightX - leftX < moduleSize * 3.0f) return null

        val topY = max(0, estAlignmentY - allowance)
        val bottomY = min(image.height - 1, estAlignmentY + allowance)
        if (bottomY - topY < moduleSize * 3.0f) return null

        return QrAlignmentPatternFinder(
            image = image,
            startX = leftX,
            startY = topY,
            width = rightX - leftX,
            height = bottomY - topY,
            moduleSize = moduleSize,
        ).find()
    }
}

private class QrAlignmentPatternFinder(
    private val image: QrBitMatrix,
    private val startX: Int,
    private val startY: Int,
    private val width: Int,
    private val height: Int,
    private val moduleSize: Float,
) {
    private val possibleCenters = ArrayList<QrAlignmentPattern>(5)
    private val crossCheckStateCount = IntArray(3)

    fun find(): QrAlignmentPattern? {
        val maxJ = startX + width
        val middleI = startY + (height ushr 1)
        val stateCount = IntArray(3)

        for (iGen in 0 until height) {
            val i = middleI + if ((iGen and 1) == 0) (iGen + 1) ushr 1 else -((iGen + 1) ushr 1)
            stateCount.fill(0)
            var j = startX
            while (j < maxJ && !image.get(j, i)) {
                j++
            }
            var currentState = 0
            while (j < maxJ) {
                if (image.get(j, i)) {
                    if (currentState == 1) {
                        stateCount[1]++
                    } else if (currentState == 2) {
                        if (foundPatternCross(stateCount)) {
                            val confirmed = handlePossibleCenter(stateCount, i, j)
                            if (confirmed != null) return confirmed
                        }
                        stateCount[0] = stateCount[2]
                        stateCount[1] = 1
                        stateCount[2] = 0
                        currentState = 1
                    } else {
                        currentState++
                        stateCount[currentState]++
                    }
                } else {
                    if (currentState == 1) {
                        currentState++
                    }
                    stateCount[currentState]++
                }
                j++
            }
            if (foundPatternCross(stateCount)) {
                val confirmed = handlePossibleCenter(stateCount, i, maxJ)
                if (confirmed != null) return confirmed
            }
        }
        return possibleCenters.firstOrNull()
    }

    private fun foundPatternCross(stateCount: IntArray): Boolean {
        val maxVariance = moduleSize / 2.0f
        for (i in 0 until 3) {
            if (abs(moduleSize - stateCount[i]) >= maxVariance) return false
        }
        return true
    }

    private fun handlePossibleCenter(stateCount: IntArray, i: Int, j: Int): QrAlignmentPattern? {
        val stateCountTotal = stateCount[0] + stateCount[1] + stateCount[2]
        val centerJ = (j - stateCount[2]) - stateCount[1] / 2.0f
        val centerI = crossCheckVertical(i, centerJ.toInt(), 2 * stateCount[1], stateCountTotal)
        if (centerI.isNaN()) return null

        val estimatedModuleSize = stateCountTotal / 3.0f
        for (center in possibleCenters) {
            if (abs(centerI - center.y) <= estimatedModuleSize &&
                abs(centerJ - center.x) <= estimatedModuleSize
            ) {
                val sizeDiff = abs(estimatedModuleSize - center.estimatedModuleSize)
                if (sizeDiff <= 1.0f || sizeDiff <= center.estimatedModuleSize) {
                    return QrAlignmentPattern(
                        x = (center.x + centerJ) / 2.0f,
                        y = (center.y + centerI) / 2.0f,
                        estimatedModuleSize = (center.estimatedModuleSize + estimatedModuleSize) / 2.0f,
                    )
                }
            }
        }
        possibleCenters.add(QrAlignmentPattern(centerJ, centerI, estimatedModuleSize))
        return null
    }

    private fun crossCheckVertical(
        startI: Int,
        centerJ: Int,
        maxCount: Int,
        originalStateCountTotal: Int,
    ): Float {
        val maxI = image.height
        val stateCount = crossCheckStateCount
        stateCount.fill(0)

        var i = startI
        while (i >= 0 && image.get(centerJ, i) && stateCount[1] <= maxCount) {
            stateCount[1]++
            i--
        }
        if (i < 0 || stateCount[1] > maxCount) return Float.NaN

        while (i >= 0 && !image.get(centerJ, i) && stateCount[0] <= maxCount) {
            stateCount[0]++
            i--
        }
        if (stateCount[0] > maxCount) return Float.NaN

        i = startI + 1
        while (i < maxI && image.get(centerJ, i) && stateCount[1] <= maxCount) {
            stateCount[1]++
            i++
        }
        if (i == maxI || stateCount[1] > maxCount) return Float.NaN

        while (i < maxI && !image.get(centerJ, i) && stateCount[2] <= maxCount) {
            stateCount[2]++
            i++
        }
        if (stateCount[2] > maxCount) return Float.NaN

        val total = stateCount[0] + stateCount[1] + stateCount[2]
        if (5 * abs(total - originalStateCountTotal) >= 2 * originalStateCountTotal) return Float.NaN
        return if (foundPatternCross(stateCount)) {
            (i - stateCount[2]) - stateCount[1] / 2.0f
        } else {
            Float.NaN
        }
    }
}
