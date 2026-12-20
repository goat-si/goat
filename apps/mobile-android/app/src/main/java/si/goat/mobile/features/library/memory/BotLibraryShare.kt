package si.goat.mobile.features.library.memory

import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import java.io.File
import java.util.UUID
import si.goat.mobile.features.bots.BotLibraryContent

/** RN features/goat-bot/openBotLibraryFile.ts:48-68. */
internal fun shareBotLibraryFile(context: Context, name: String, content: BotLibraryContent, now: () -> Long = System::currentTimeMillis) {
    val directory = File(context.cacheDir, "bot-library").apply { mkdirs() }
    // RN lib/attachmentDownload.ts:17,84-105: prune expired downloads before creating a new one.
    val cutoff = now() - 24 * 60 * 60 * 1000L
    directory.listFiles()?.filter { it.isFile && it.lastModified() in 1 until cutoff }?.forEach { file ->
        if (!file.delete()) android.util.Log.w("BotLibraryShare", "Could not remove an expired cached file")
    }
    val safeName = name.substringAfterLast('/').replace(Regex("[^A-Za-z0-9._-]"), "_").ifEmpty { "file" }
    val file = File(directory, "${UUID.randomUUID()}-$safeName")
    file.writeBytes(content.bytes)
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.bot-library", file)
    val intent = Intent(Intent.ACTION_SEND).setType(content.mimeType)
        .putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    context.startActivity(Intent.createChooser(intent, null))
}
