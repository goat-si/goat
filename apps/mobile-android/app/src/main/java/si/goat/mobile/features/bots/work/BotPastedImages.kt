package si.goat.mobile.features.bots.work

import android.content.Context
import android.net.Uri
import android.webkit.MimeTypeMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

internal data class BotPastedImage(val file: Uri, val mimeType: String)

/**
 * Copies pasted images into private storage. The clipboard's read grant can end before the message is sent, and RN's
 * native editor copies a paste for the same reason (GoatBotComposer.tsx onPasteImages).
 *
 * The copy is the only one the draft has, so it stays out of the cache folder, which Clear caches and Android empty
 * (ThreadComposerPaste.kt keeps thread images in the same place).
 */
internal object BotPastedImages {
    private const val DIRECTORY = "goat-bot-paste"
    private const val KEEP_MS = 24 * 60 * 60 * 1000L

    /** Copies made since the app started. A bot draft lives in memory, so only these can still be unsent. */
    private val madeByThisRun: MutableSet<String> = ConcurrentHashMap.newKeySet()

    /** Null when the image cannot be read. A copy one byte over the limit lets the attachment rules name the limit. */
    suspend fun copy(context: Context, source: Uri): BotPastedImage? = withContext(Dispatchers.IO) {
        val directory = File(context.noBackupFilesDir, DIRECTORY).apply { mkdirs() }
        val now = System.currentTimeMillis()
        directory.listFiles()?.forEach { if (it.path !in madeByThisRun && now - it.lastModified() > KEEP_MS) it.delete() }
        val declared = runCatching { context.contentResolver.getType(source) }.getOrNull()?.substringBefore(';')?.trim()?.lowercase()
        val fromName = MimeTypeMap.getSingleton().getMimeTypeFromExtension(source.toString().substringAfterLast('.', "").lowercase())
        val mimeType = listOfNotNull(declared, fromName).firstOrNull { it.startsWith("image/") }
            ?: if (source.toString().endsWith(".png", ignoreCase = true)) "image/png" else "image/jpeg"
        val extension = when (mimeType) {
            "image/jpeg", "image/jpg" -> "jpg"
            else -> mimeType.substringAfter('/').filter(Char::isLetterOrDigit).ifEmpty { "img" }
        }
        val target = File(directory, "pasted-image-${UUID.randomUUID().toString().take(8)}.$extension")
        madeByThisRun += target.path
        try {
            val limit = COMPOSER_MAX_IMAGE_BYTES + 1L
            var total = 0L
            val input = context.contentResolver.openInputStream(source) ?: return@withContext null
            input.use { stream ->
                target.outputStream().use { out ->
                    val buffer = ByteArray(16 * 1024)
                    while (total < limit) {
                        val read = stream.read(buffer, 0, minOf(buffer.size.toLong(), limit - total).toInt())
                        if (read <= 0) break
                        out.write(buffer, 0, read)
                        total += read
                    }
                }
            }
            BotPastedImage(Uri.fromFile(target), mimeType)
        } catch (cancelled: CancellationException) {
            target.delete()
            throw cancelled
        } catch (_: Exception) {
            target.delete()
            null
        }
    }
}
