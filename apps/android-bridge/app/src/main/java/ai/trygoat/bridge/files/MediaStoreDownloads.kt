package ai.trygoat.bridge.files

import android.content.ContentValues
import android.content.Context
import android.os.Environment
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import java.io.File
import java.io.IOException

/** Puts a file into Download/GOAT. Android needs no permission for files an app adds itself. */
class MediaStoreDownloads(private val context: Context) : PhoneDownloads {
    override fun save(name: String, content: File): String {
        val resolver = context.contentResolver
        val type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, type ?: "application/octet-stream")
            put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS + "/GOAT")
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val address = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: throw IOException("no entry")
        try {
            val target = resolver.openOutputStream(address) ?: throw IOException("no file")
            target.use { out -> content.inputStream().use { it.copyTo(out) } }
            resolver.update(address, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null)
        } catch (error: Exception) {
            resolver.delete(address, null, null)
            throw error
        }
        // Android adds a number when the name is taken.
        return resolver.query(address, arrayOf(MediaStore.MediaColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null } ?: name
    }
}
