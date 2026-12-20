package si.goat.mobile.features.pairing.qr

import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

internal data class QrFinderPattern(
    val x: Float,
    val y: Float,
    val estimatedModuleSize: Float,
    val count: Int = 1,
) {
    fun aboutEquals(moduleSize: Float, i: Float, j: Float): Boolean {
        if (abs(i - y) <= moduleSize && abs(j - x) <= moduleSize) {
            val sizeDiff = abs(moduleSize - estimatedModuleSize)
            return sizeDiff <= 1.0f || sizeDiff <= estimatedModuleSize
        }
        return false
    }

    fun combineEstimate(i: Float, j: Float, newModuleSize: Float): QrFinderPattern {
        val combinedCount = count + 1
        val combinedX = (count * x + j) / combinedCount
        val combinedY = (count * y + i) / combinedCount
        val combinedModuleSize = (count * estimatedModuleSize + newModuleSize) / combinedCount
        return QrFinderPattern(combinedX, combinedY, combinedModuleSize, combinedCount)
    }
}

/** Ordered finder triplet: `(bottomLeft, topLeft, topRight)` in right-handed image coordinates. */
internal data class QrFinderTriplet(
    val bottomLeft: QrFinderPattern,
    val topLeft: QrFinderPattern,
    val topRight: QrFinderPattern,
)

/**
 * Locates candidate 1:1:3:1:1 QR finder patterns in a [QrBitMatrix] and ranks geometrically valid
 * finder triplets (tolerant to rotation, perspective skew, blur, and background clutter).
 */
internal class QrFinderPatternFinder(
    private val image: QrBitMatrix,
) {
    private val possibleCenters = ArrayList<QrFinderPattern>(16)
    private val crossCheckStateCount = IntArray(5)

    fun findCandidateTriplets(fineScan: Boolean): List<QrFinderTriplet> {
        possibleCenters.clear()
        val maxI = image.height
        val maxJ = image.width

        val iSkip = if (fineScan) {
            1
        } else {
            (maxI / 240).coerceIn(2, 4)
        }

        val stateCount = IntArray(5)
        var i = iSkip - 1
        while (i < maxI) {
            stateCount.fill(0)
            var currentState = 0
            var j = 0
            while (j < maxJ) {
                if (image.get(j, i)) {
                    // Black pixel
                    if ((currentState and 1) == 1) {
                        currentState++
                    }
                    stateCount[currentState]++
                } else {
                    // White pixel
                    if ((currentState and 1) == 0) {
                        if (currentState == 4) {
                            if (foundPatternCross(stateCount)) {
                                val confirmed = handlePossibleCenter(stateCount, i, j)
                                if (confirmed) {
                                    stateCount.fill(0)
                                    currentState = 0
                                } else {
                                    shiftCounts2(stateCount)
                                    currentState = 3
                                }
                            } else {
                                shiftCounts2(stateCount)
                                currentState = 3
                            }
                        } else {
                            currentState++
                            stateCount[currentState]++
                        }
                    } else {
                        stateCount[currentState]++
                    }
                }
                j++
            }
            if (foundPatternCross(stateCount)) {
                handlePossibleCenter(stateCount, i, maxJ)
            }
            i += iSkip
        }

        return selectRankedTriplets()
    }

    private fun handlePossibleCenter(stateCount: IntArray, i: Int, j: Int): Boolean {
        val stateCountTotal = stateCount[0] + stateCount[1] + stateCount[2] + stateCount[3] + stateCount[4]
        var centerJ = centerFromEnd(stateCount, j)
        val centerI = crossCheckVertical(i, centerJ.toInt(), stateCount[2], stateCountTotal)
        if (centerI.isNaN()) return false

        centerJ = crossCheckHorizontal(centerJ.toInt(), centerI.toInt(), stateCount[2], stateCountTotal)
        if (centerJ.isNaN()) return false

        if (!crossCheckDiagonal(centerI.toInt(), centerJ.toInt())) return false

        val estimatedModuleSize = stateCountTotal / 7.0f
        for (idx in possibleCenters.indices) {
            val center = possibleCenters[idx]
            if (center.aboutEquals(estimatedModuleSize, centerI, centerJ)) {
                possibleCenters[idx] = center.combineEstimate(centerI, centerJ, estimatedModuleSize)
                return true
            }
        }
        possibleCenters.add(QrFinderPattern(centerJ, centerI, estimatedModuleSize, 1))
        return true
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
        while (i >= 0 && image.get(centerJ, i)) {
            stateCount[2]++
            i--
        }
        if (i < 0) return Float.NaN

        while (i >= 0 && !image.get(centerJ, i) && stateCount[1] <= maxCount) {
            stateCount[1]++
            i--
        }
        if (i < 0 || stateCount[1] > maxCount) return Float.NaN

        while (i >= 0 && image.get(centerJ, i) && stateCount[0] <= maxCount) {
            stateCount[0]++
            i--
        }
        if (stateCount[0] > maxCount) return Float.NaN

        i = startI + 1
        while (i < maxI && image.get(centerJ, i)) {
            stateCount[2]++
            i++
        }
        if (i == maxI) return Float.NaN

        while (i < maxI && !image.get(centerJ, i) && stateCount[3] < maxCount) {
            stateCount[3]++
            i++
        }
        if (i == maxI || stateCount[3] >= maxCount) return Float.NaN

        while (i < maxI && image.get(centerJ, i) && stateCount[4] < maxCount) {
            stateCount[4]++
            i++
        }
        if (stateCount[4] >= maxCount) return Float.NaN

        val stateCountTotal = stateCount[0] + stateCount[1] + stateCount[2] + stateCount[3] + stateCount[4]
        if (5 * abs(stateCountTotal - originalStateCountTotal) >= 2 * originalStateCountTotal) {
            return Float.NaN
        }
        return if (foundPatternCross(stateCount)) centerFromEnd(stateCount, i) else Float.NaN
    }

    private fun crossCheckHorizontal(
        startJ: Int,
        centerI: Int,
        maxCount: Int,
        originalStateCountTotal: Int,
    ): Float {
        val maxJ = image.width
        val stateCount = crossCheckStateCount
        stateCount.fill(0)

        var j = startJ
        while (j >= 0 && image.get(j, centerI)) {
            stateCount[2]++
            j--
        }
        if (j < 0) return Float.NaN

        while (j >= 0 && !image.get(j, centerI) && stateCount[1] <= maxCount) {
            stateCount[1]++
            j--
        }
        if (j < 0 || stateCount[1] > maxCount) return Float.NaN

        while (j >= 0 && image.get(j, centerI) && stateCount[0] <= maxCount) {
            stateCount[0]++
            j--
        }
        if (stateCount[0] > maxCount) return Float.NaN

        j = startJ + 1
        while (j < maxJ && image.get(j, centerI)) {
            stateCount[2]++
            j++
        }
        if (j == maxJ) return Float.NaN

        while (j < maxJ && !image.get(j, centerI) && stateCount[3] < maxCount) {
            stateCount[3]++
            j++
        }
        if (j == maxJ || stateCount[3] >= maxCount) return Float.NaN

        while (j < maxJ && image.get(j, centerI) && stateCount[4] < maxCount) {
            stateCount[4]++
            j++
        }
        if (stateCount[4] >= maxCount) return Float.NaN

        val stateCountTotal = stateCount[0] + stateCount[1] + stateCount[2] + stateCount[3] + stateCount[4]
        if (5 * abs(stateCountTotal - originalStateCountTotal) >= originalStateCountTotal) {
            return Float.NaN
        }
        return if (foundPatternCross(stateCount)) centerFromEnd(stateCount, j) else Float.NaN
    }

    private fun crossCheckDiagonal(centerI: Int, centerJ: Int): Boolean {
        val stateCount = crossCheckStateCount
        stateCount.fill(0)

        var i = 0
        while (centerI >= i && centerJ >= i && image.get(centerJ - i, centerI - i)) {
            stateCount[2]++
            i++
        }
        if (stateCount[2] == 0) return false

        while (centerI >= i && centerJ >= i && !image.get(centerJ - i, centerI - i)) {
            stateCount[1]++
            i++
        }
        if (stateCount[1] == 0) return false

        while (centerI >= i && centerJ >= i && image.get(centerJ - i, centerI - i)) {
            stateCount[0]++
            i++
        }
        if (stateCount[0] == 0) return false

        val maxI = image.height
        val maxJ = image.width
        i = 1
        while (centerI + i < maxI && centerJ + i < maxJ && image.get(centerJ + i, centerI + i)) {
            stateCount[2]++
            i++
        }
        while (centerI + i < maxI && centerJ + i < maxJ && !image.get(centerJ + i, centerI + i)) {
            stateCount[3]++
            i++
        }
        if (stateCount[3] == 0) return false

        while (centerI + i < maxI && centerJ + i < maxJ && image.get(centerJ + i, centerI + i)) {
            stateCount[4]++
            i++
        }
        if (stateCount[4] == 0) return false

        return foundPatternDiagonal(stateCount)
    }

    private fun selectRankedTriplets(): List<QrFinderTriplet> {
        if (possibleCenters.size < 3) return emptyList()

        // Prefer confirmed patterns (count >= 2); fall back to all if fewer than 3 confirmed.
        val confirmed = possibleCenters.filter { it.count >= 2 }
        val pool = (if (confirmed.size >= 3) confirmed else possibleCenters)
            .sortedByDescending { it.count }
            .take(MAX_PATTERNS_FOR_TRIPLET_SEARCH)

        data class ScoredTriplet(val triplet: QrFinderTriplet, val score: Float)

        val scored = ArrayList<ScoredTriplet>()
        val n = pool.size
        for (aIdx in 0 until n - 2) {
            val a = pool[aIdx]
            for (bIdx in aIdx + 1 until n - 1) {
                val b = pool[bIdx]
                for (cIdx in bIdx + 1 until n) {
                    val c = pool[cIdx]

                    val minMod = min(a.estimatedModuleSize, min(b.estimatedModuleSize, c.estimatedModuleSize))
                    val maxMod = max(a.estimatedModuleSize, max(b.estimatedModuleSize, c.estimatedModuleSize))
                    if (minMod <= 0.5f || maxMod / minMod > MAX_MODULE_SIZE_RATIO) continue

                    val dAB = distance(a, b)
                    val dBC = distance(b, c)
                    val dCA = distance(c, a)

                    // Longest side connects bottomLeft and topRight; opposite vertex is topLeft.
                    val topLeft: QrFinderPattern
                    val p1: QrFinderPattern
                    val p2: QrFinderPattern
                    val hyp: Float
                    val leg1: Float
                    val leg2: Float
                    when {
                        dAB >= dBC && dAB >= dCA -> {
                            topLeft = c; p1 = a; p2 = b; hyp = dAB; leg1 = dCA; leg2 = dBC
                        }
                        dBC >= dAB && dBC >= dCA -> {
                            topLeft = a; p1 = b; p2 = c; hyp = dBC; leg1 = dAB; leg2 = dCA
                        }
                        else -> {
                            topLeft = b; p1 = c; p2 = a; hyp = dCA; leg1 = dBC; leg2 = dAB
                        }
                    }

                    val avgMod = (a.estimatedModuleSize + b.estimatedModuleSize + c.estimatedModuleSize) / 3.0f
                    if (leg1 < 9.5f * avgMod || leg2 < 9.5f * avgMod) continue
                    val legRatio = max(leg1, leg2) / min(leg1, leg2)
                    if (legRatio > MAX_LEG_RATIO) continue

                    val cosTheta = (leg1 * leg1 + leg2 * leg2 - hyp * hyp) / (2.0f * leg1 * leg2)
                    if (abs(cosTheta) > MAX_ABS_COS_ANGLE) continue

                    // Order p1, p2 into (bottomLeft, topRight) using 2D cross product.
                    // In image coords (+x right, +y down), (TR - TL) x (BL - TL) > 0.
                    val cross = (p2.x - topLeft.x) * (p1.y - topLeft.y) - (p2.y - topLeft.y) * (p1.x - topLeft.x)
                    val bottomLeft = if (cross >= 0.0f) p1 else p2
                    val topRight = if (cross >= 0.0f) p2 else p1

                    val sizeSpread = (maxMod - minMod) / avgMod
                    val countBonus = 1.0f / (1.0f + (a.count + b.count + c.count).toFloat() * 0.25f)
                    val score = sizeSpread * 2.0f + (legRatio - 1.0f) * 2.5f + abs(cosTheta) * 3.0f + countBonus
                    scored.add(ScoredTriplet(QrFinderTriplet(bottomLeft, topLeft, topRight), score))
                }
            }
        }

        if (scored.isEmpty()) return emptyList()
        scored.sortBy { it.score }
        return scored.take(MAX_CANDIDATE_TRIPLETS).map { it.triplet }
    }

    companion object {
        private const val MAX_PATTERNS_FOR_TRIPLET_SEARCH = 24
        private const val MAX_CANDIDATE_TRIPLETS = 8
        private const val MAX_MODULE_SIZE_RATIO = 1.85f
        private const val MAX_LEG_RATIO = 1.75f
        private const val MAX_ABS_COS_ANGLE = 0.55f

        private fun centerFromEnd(stateCount: IntArray, end: Int): Float =
            (end - stateCount[4] - stateCount[3]) - stateCount[2] / 2.0f

        private fun shiftCounts2(stateCount: IntArray) {
            stateCount[0] = stateCount[2]
            stateCount[1] = stateCount[3]
            stateCount[2] = stateCount[4]
            stateCount[3] = 1
            stateCount[4] = 0
        }

        private fun foundPatternCross(stateCount: IntArray): Boolean {
            var total = 0
            for (i in 0 until 5) {
                val c = stateCount[i]
                if (c == 0) return false
                total += c
            }
            if (total < 7) return false
            val moduleSize = total / 7.0f
            val maxVariance = moduleSize * 0.55f
            return abs(moduleSize - stateCount[0]) < maxVariance &&
                abs(moduleSize - stateCount[1]) < maxVariance &&
                abs(3.0f * moduleSize - stateCount[2]) < 3.0f * maxVariance &&
                abs(moduleSize - stateCount[3]) < maxVariance &&
                abs(moduleSize - stateCount[4]) < maxVariance
        }

        private fun foundPatternDiagonal(stateCount: IntArray): Boolean {
            var total = 0
            for (i in 0 until 5) {
                val c = stateCount[i]
                if (c == 0) return false
                total += c
            }
            if (total < 7) return false
            val moduleSize = total / 7.0f
            val maxVariance = moduleSize * 0.75f
            return abs(moduleSize - stateCount[0]) < maxVariance &&
                abs(moduleSize - stateCount[1]) < maxVariance &&
                abs(3.0f * moduleSize - stateCount[2]) < 3.0f * maxVariance &&
                abs(moduleSize - stateCount[3]) < maxVariance &&
                abs(moduleSize - stateCount[4]) < maxVariance
        }

        internal fun distance(a: QrFinderPattern, b: QrFinderPattern): Float =
            hypot((a.x - b.x).toDouble(), (a.y - b.y).toDouble()).toFloat()
    }
}
