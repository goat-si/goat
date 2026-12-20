package si.goat.mobile.features.pairing.qr

/**
 * Reed-Solomon error-correction decoder over GF(256) with the QR Code primitive polynomial
 * `x^8 + x^4 + x^3 + x^2 + 1` (`0x11D`), generator `alpha = 2`, and first consecutive root
 * `alpha^0 = 1` (FCR = 0).
 */
internal object QrReedSolomon {
    private const val PRIMITIVE = 0x011D
    private const val FIELD_SIZE = 256

    private val expTable = IntArray(FIELD_SIZE)
    private val logTable = IntArray(FIELD_SIZE)

    init {
        var x = 1
        for (i in 0 until FIELD_SIZE) {
            expTable[i] = x
            x = x shl 1
            if (x >= FIELD_SIZE) {
                x = (x xor PRIMITIVE) and (FIELD_SIZE - 1)
            }
        }
        for (i in 0 until FIELD_SIZE - 1) {
            logTable[expTable[i]] = i
        }
    }

    internal fun exp(a: Int): Int = expTable[a]

    internal fun log(a: Int): Int {
        require(a != 0) { "log(0) is undefined in GF(256)" }
        return logTable[a]
    }

    internal fun inverse(a: Int): Int {
        require(a != 0) { "inverse(0) is undefined in GF(256)" }
        return expTable[255 - logTable[a]]
    }

    internal fun multiply(a: Int, b: Int): Int {
        if (a == 0 || b == 0) return 0
        return expTable[(logTable[a] + logTable[b]) % 255]
    }

    /**
     * Corrects errors in [received] (length = dataCodewords + [ecCount]) in place.
     *
     * @return `true` if the block had zero errors or was successfully corrected (and passes a
     * post-correction zero-syndrome check), `false` if uncorrectable.
     */
    fun decode(received: IntArray, ecCount: Int): Boolean {
        if (ecCount <= 0 || received.size <= ecCount) return false

        // Compute syndromes S_i = received(alpha^i) for i = 0 until ecCount.
        val syndromeCoeffs = IntArray(ecCount)
        var noError = true
        for (i in 0 until ecCount) {
            val eval = evaluateArray(received, expTable[i])
            syndromeCoeffs[ecCount - 1 - i] = eval
            if (eval != 0) noError = false
        }
        if (noError) return true

        val syndrome = GfPoly(syndromeCoeffs)
        val (sigma, omega) = runEuclideanAlgorithm(buildMonomial(ecCount, 1), syndrome, ecCount)
            ?: return false

        val errorLocations = findErrorLocations(sigma) ?: return false
        val errorMagnitudes = findErrorMagnitudes(omega, errorLocations)

        for (i in errorLocations.indices) {
            val pos = received.size - 1 - logTable[errorLocations[i]]
            if (pos < 0 || pos >= received.size) return false
            received[pos] = received[pos] xor errorMagnitudes[i]
        }

        // Verify all syndromes vanish after correction to prevent silent miscorrection.
        for (i in 0 until ecCount) {
            if (evaluateArray(received, expTable[i]) != 0) return false
        }
        return true
    }

    /** Computes [ecCount] RS parity codewords for [data] (used by unit tests to craft valid blocks). */
    internal fun computeParity(data: IntArray, ecCount: Int): IntArray {
        var generator = GfPoly(intArrayOf(1))
        for (i in 0 until ecCount) {
            generator = generator.multiply(GfPoly(intArrayOf(1, expTable[i])))
        }
        val info = IntArray(data.size + ecCount)
        data.copyInto(info)
        val remainder = GfPoly(info).divideRemainder(generator)
        val parity = IntArray(ecCount)
        val remCoeffs = remainder.coeffs
        val offset = ecCount - remCoeffs.size
        for (i in remCoeffs.indices) {
            parity[offset + i] = remCoeffs[i]
        }
        return parity
    }

    private fun evaluateArray(poly: IntArray, a: Int): Int {
        if (a == 0) return poly[poly.lastIndex]
        var result = poly[0]
        if (a == 1) {
            for (i in 1 until poly.size) {
                result = result xor poly[i]
            }
            return result
        }
        for (i in 1 until poly.size) {
            result = multiply(a, result) xor poly[i]
        }
        return result
    }

    private fun buildMonomial(degree: Int, coeff: Int): GfPoly {
        if (coeff == 0) return GfPoly.ZERO
        val coeffs = IntArray(degree + 1)
        coeffs[0] = coeff
        return GfPoly(coeffs)
    }

    private fun runEuclideanAlgorithm(aIn: GfPoly, bIn: GfPoly, r: Int): Pair<GfPoly, GfPoly>? {
        var a = aIn
        var b = bIn
        if (a.degree < b.degree) {
            val tmp = a
            a = b
            b = tmp
        }

        var rLast = a
        var rCur = b
        var tLast = GfPoly.ZERO
        var tCur = GfPoly.ONE
        val halfR = r ushr 1

        while (rCur.degree >= halfR) {
            val rLastLast = rLast
            val tLastLast = tLast
            rLast = rCur
            tLast = tCur

            if (rLast.isZero) return null
            rCur = rLastLast
            var q = GfPoly.ZERO
            val denomLeadTerm = rLast.leadingCoeff
            val dltInverse = inverse(denomLeadTerm)
            while (rCur.degree >= rLast.degree && !rCur.isZero) {
                val degreeDiff = rCur.degree - rLast.degree
                val scale = multiply(rCur.leadingCoeff, dltInverse)
                q = q.addOrSubtract(buildMonomial(degreeDiff, scale))
                rCur = rCur.addOrSubtract(rLast.multiplyByMonomial(degreeDiff, scale))
            }
            tCur = q.multiply(tLast).addOrSubtract(tLastLast)
            if (rCur.degree >= rLast.degree) return null
        }

        val sigmaTildeAtZero = tCur.coeffOfDegree(0)
        if (sigmaTildeAtZero == 0) return null
        val inv = inverse(sigmaTildeAtZero)
        return tCur.multiplyScalar(inv) to rCur.multiplyScalar(inv)
    }

    private fun findErrorLocations(errorLocator: GfPoly): IntArray? {
        val numErrors = errorLocator.degree
        if (numErrors == 1) {
            return intArrayOf(errorLocator.coeffOfDegree(1))
        }
        val result = IntArray(numErrors)
        var found = 0
        for (i in 1 until FIELD_SIZE) {
            if (found >= numErrors) break
            if (errorLocator.evaluateAt(i) == 0) {
                result[found++] = inverse(i)
            }
        }
        if (found != numErrors) return null
        return result
    }

    private fun findErrorMagnitudes(errorEvaluator: GfPoly, errorLocations: IntArray): IntArray {
        val s = errorLocations.size
        val result = IntArray(s)
        for (i in 0 until s) {
            val xiInverse = inverse(errorLocations[i])
            var denominator = 1
            for (j in 0 until s) {
                if (i != j) {
                    val term = multiply(errorLocations[j], xiInverse)
                    val termPlus1 = if ((term and 1) == 0) term or 1 else term and 1.inv()
                    denominator = multiply(denominator, termPlus1)
                }
            }
            result[i] = multiply(errorEvaluator.evaluateAt(xiInverse), inverse(denominator))
        }
        return result
    }

    private class GfPoly(rawCoeffs: IntArray) {
        val coeffs: IntArray

        init {
            var firstNonZero = 0
            while (firstNonZero < rawCoeffs.size && rawCoeffs[firstNonZero] == 0) {
                firstNonZero++
            }
            coeffs = if (firstNonZero == rawCoeffs.size) {
                intArrayOf(0)
            } else if (firstNonZero == 0) {
                rawCoeffs
            } else {
                rawCoeffs.copyOfRange(firstNonZero, rawCoeffs.size)
            }
        }

        val degree: Int get() = coeffs.size - 1
        val isZero: Boolean get() = coeffs[0] == 0
        val leadingCoeff: Int get() = coeffs[0]

        fun coeffOfDegree(d: Int): Int {
            val idx = coeffs.size - 1 - d
            return if (idx in coeffs.indices) coeffs[idx] else 0
        }

        fun evaluateAt(a: Int): Int {
            if (a == 0) return coeffOfDegree(0)
            var result = coeffs[0]
            if (a == 1) {
                for (i in 1 until coeffs.size) result = result xor coeffs[i]
                return result
            }
            for (i in 1 until coeffs.size) {
                result = multiply(a, result) xor coeffs[i]
            }
            return result
        }

        fun addOrSubtract(other: GfPoly): GfPoly {
            if (isZero) return other
            if (other.isZero) return this
            val smaller = if (coeffs.size > other.coeffs.size) other.coeffs else coeffs
            val larger = if (coeffs.size > other.coeffs.size) coeffs else other.coeffs
            val sumDiff = IntArray(larger.size)
            val lengthDiff = larger.size - smaller.size
            larger.copyInto(sumDiff, 0, 0, lengthDiff)
            for (i in lengthDiff until larger.size) {
                sumDiff[i] = smaller[i - lengthDiff] xor larger[i]
            }
            return GfPoly(sumDiff)
        }

        fun multiply(other: GfPoly): GfPoly {
            if (isZero || other.isZero) return ZERO
            val a = coeffs
            val b = other.coeffs
            val product = IntArray(a.size + b.size - 1)
            for (i in a.indices) {
                val ai = a[i]
                if (ai == 0) continue
                for (j in b.indices) {
                    product[i + j] = product[i + j] xor multiply(ai, b[j])
                }
            }
            return GfPoly(product)
        }

        fun multiplyScalar(scalar: Int): GfPoly {
            if (scalar == 0) return ZERO
            if (scalar == 1) return this
            return GfPoly(IntArray(coeffs.size) { multiply(coeffs[it], scalar) })
        }

        fun multiplyByMonomial(degree: Int, coeff: Int): GfPoly {
            if (coeff == 0) return ZERO
            val product = IntArray(coeffs.size + degree)
            for (i in coeffs.indices) {
                product[i] = multiply(coeffs[i], coeff)
            }
            return GfPoly(product)
        }

        fun divideRemainder(divisor: GfPoly): GfPoly {
            var remainder = this
            val invLead = inverse(divisor.leadingCoeff)
            while (remainder.degree >= divisor.degree && !remainder.isZero) {
                val degreeDiff = remainder.degree - divisor.degree
                val scale = multiply(remainder.leadingCoeff, invLead)
                remainder = remainder.addOrSubtract(divisor.multiplyByMonomial(degreeDiff, scale))
            }
            return remainder
        }

        companion object {
            val ZERO = GfPoly(intArrayOf(0))
            val ONE = GfPoly(intArrayOf(1))
        }
    }
}
