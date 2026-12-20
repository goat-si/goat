package si.goat.mobile.features.richcontent.media

import kotlinx.coroutines.CancellationException
import si.goat.mobile.features.richcontent.RichContentSharing
import java.io.File
import java.io.FileOutputStream
import java.util.UUID

/**
 * Writes raw media [bytes] into [target]. Injectable in unit tests so failing, cancelled, and
 * concurrent-release writes can be exercised deterministically without sleeps.
 */
internal typealias MediaTempFileWriter = (target: File, bytes: ByteArray) -> Unit

private const val MEDIA_TEMP_WRITE_CHUNK_BYTES = 64 * 1024

/**
 * Allocates a unique temp file path under `<cacheDir>/<folderName>/`, creating the folder if
 * needed. The caller owns the returned [File] in a `try`/`finally` until ownership is handed over.
 */
internal fun createMediaTempFilePath(
    cacheDir: File,
    folderName: String,
    fileName: String,
    fallbackName: String,
): File {
    val folder = File(cacheDir, folderName).apply { mkdirs() }
    val safeName = RichContentSharing.safeFileName(fileName.ifBlank { fallbackName })
    return File(folder, "${UUID.randomUUID()}-$safeName")
}

/**
 * Writes [bytes] into [target] in bounded chunks, checking [isAborted] and thread interruption
 * between chunks so a large write stops promptly when the controller is released or superseded.
 *
 * Returns `true` if all bytes were written and [isAborted] remained `false`; returns `false` if
 * [isAborted] became `true` so the caller can delete [target] in its `finally` block.
 */
internal fun writeMediaTempBytes(
    target: File,
    bytes: ByteArray,
    isAborted: () -> Boolean,
): Boolean {
    FileOutputStream(target).use { output ->
        var offset = 0
        while (offset < bytes.size) {
            if (isAborted()) return false
            if (Thread.currentThread().isInterrupted) {
                throw CancellationException("Media temp file write interrupted")
            }
            val count = minOf(MEDIA_TEMP_WRITE_CHUNK_BYTES, bytes.size - offset)
            output.write(bytes, offset, count)
            offset += count
        }
        output.flush()
    }
    return !isAborted()
}
