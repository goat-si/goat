package si.goat.mobile.features.pairing.qr

/**
 * Compact 2D bit matrix backed by a packed [IntArray] (32 horizontal pixels per [Int] word).
 *
 * Bit `(x, y)` is stored at word `y * rowSize + (x ushr 5)`, bit `(x and 31)`.
 */
internal class QrBitMatrix(
    val width: Int,
    val height: Int = width,
) {
    val rowSize: Int = (width + 31) ushr 5
    val bits: IntArray = IntArray(rowSize * height)

    init {
        require(width > 0 && height > 0) { "QrBitMatrix dimensions must be positive: ${width}x$height" }
    }

    fun get(x: Int, y: Int): Boolean {
        val offset = y * rowSize + (x ushr 5)
        return ((bits[offset] ushr (x and 31)) and 1) != 0
    }

    fun getSafe(x: Int, y: Int): Boolean {
        if (x < 0 || y < 0 || x >= width || y >= height) return false
        return get(x, y)
    }

    fun set(x: Int, y: Int) {
        val offset = y * rowSize + (x ushr 5)
        bits[offset] = bits[offset] or (1 shl (x and 31))
    }

    fun clear(x: Int, y: Int) {
        val offset = y * rowSize + (x ushr 5)
        bits[offset] = bits[offset] and (1 shl (x and 31)).inv()
    }

    fun flip(x: Int, y: Int) {
        val offset = y * rowSize + (x ushr 5)
        bits[offset] = bits[offset] xor (1 shl (x and 31))
    }

    fun setRegion(left: Int, top: Int, regionWidth: Int, regionHeight: Int) {
        val right = (left + regionWidth).coerceAtMost(width)
        val bottom = (top + regionHeight).coerceAtMost(height)
        val startX = left.coerceAtLeast(0)
        val startY = top.coerceAtLeast(0)
        for (y in startY until bottom) {
            val rowOffset = y * rowSize
            for (x in startX until right) {
                bits[rowOffset + (x ushr 5)] = bits[rowOffset + (x ushr 5)] or (1 shl (x and 31))
            }
        }
    }

    /** Returns a word-wise inverted copy of this matrix (light-on-dark -> dark-on-light). */
    fun invertedCopy(): QrBitMatrix {
        val copy = QrBitMatrix(width, height)
        val dst = copy.bits
        val src = bits
        val remBits = width and 31
        val tailMask = if (remBits == 0) -1 else (1 shl remBits) - 1
        var rowOffset = 0
        for (y in 0 until height) {
            val lastCol = rowSize - 1
            for (i in 0 until lastCol) {
                dst[rowOffset + i] = src[rowOffset + i].inv()
            }
            dst[rowOffset + lastCol] = src[rowOffset + lastCol].inv() and tailMask
            rowOffset += rowSize
        }
        return copy
    }

    /** Returns the transpose `(x, y) -> (y, x)` of a square matrix (used for mirrored QR codes). */
    fun transposedCopy(): QrBitMatrix {
        val copy = QrBitMatrix(height, width)
        for (y in 0 until height) {
            for (x in 0 until width) {
                if (get(x, y)) {
                    copy.set(y, x)
                }
            }
        }
        return copy
    }
}
