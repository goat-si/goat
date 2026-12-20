package si.goat.mobile.features.pairing.qr

import si.goat.mobile.features.pairing.flow.QrCameraFrame
import si.goat.mobile.features.pairing.flow.QrFrameDecoder

/**
 * Pure Kotlin QR Code (ISO/IEC 18004, versions 1-40) decoder operating on 8-bit grayscale camera
 * luma planes with zero Android or third-party dependencies.
 *
 * Handles normal, inverted (light-on-dark), rotated, perspective-skewed, and mirrored QR codes.
 */
object QrDecoder {
    /**
     * Decodes a QR code from an 8-bit grayscale luma buffer.
     *
     * @param luma Y-plane bytes (`0..255` unsigned per pixel).
     * @param width Frame width in pixels.
     * @param height Frame height in pixels.
     * @param rowStride Number of bytes between consecutive rows (`>= width`).
     * @return The decoded text payload, or `null` if no valid QR code was found.
     */
    fun decode(luma: ByteArray, width: Int, height: Int, rowStride: Int): String? {
        if (width < 21 || height < 21 || rowStride < width) return null
        val requiredBytes = (height - 1).toLong() * rowStride.toLong() + width.toLong()
        if (requiredBytes > luma.size.toLong()) return null

        // Pass 1: local adaptive hybrid binarizer (normal + inverted), fast finder scan.
        val local = QrBinarizer.binarizeLocal(luma, width, height, rowStride)
        tryDecodeMatrix(local, fineScan = false)?.let { return it }

        val localInv = local.invertedCopy()
        tryDecodeMatrix(localInv, fineScan = false)?.let { return it }

        // Pass 2: global Otsu threshold fallback (handles huge close-up modules or uniform scenes).
        val global = QrBinarizer.binarizeGlobal(luma, width, height, rowStride)
        tryDecodeMatrix(global, fineScan = false)?.let { return it }

        val globalInv = global.invertedCopy()
        tryDecodeMatrix(globalInv, fineScan = false)?.let { return it }

        // Pass 3: fine row-by-row finder scan on local binarized frames for very small/dense codes.
        if (height >= 480) {
            tryDecodeMatrix(local, fineScan = true)?.let { return it }
            tryDecodeMatrix(localInv, fineScan = true)?.let { return it }
        }
        return null
    }

    private fun tryDecodeMatrix(matrix: QrBitMatrix, fineScan: Boolean): String? {
        val triplets = QrFinderPatternFinder(matrix).findCandidateTriplets(fineScan)
        if (triplets.isEmpty()) return null

        val detector = QrDetector(matrix)
        for (triplet in triplets) {
            val grids = detector.sampleCandidateGrids(triplet)
            for (grid in grids) {
                QrMatrixDecoder.decode(grid)?.let { return it }
            }
        }
        return null
    }
}

/**
 * [QrFrameDecoder] implementation wired into `LiveQRScannerView` that decodes Camera2 Y-plane
 * luma frames via [QrDecoder].
 */
class LumaQrFrameDecoder : QrFrameDecoder {
    override fun decode(frame: QrCameraFrame): String? =
        QrDecoder.decode(
            luma = frame.lumaBytes,
            width = frame.width,
            height = frame.height,
            rowStride = frame.rowStride,
        )
}
