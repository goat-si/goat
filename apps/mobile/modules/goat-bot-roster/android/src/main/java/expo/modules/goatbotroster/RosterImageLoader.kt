package expo.modules.goatbotroster

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.util.LruCache
import java.io.File
import java.util.concurrent.Executors

/**
 * Loads a bot photo for the roster: only a file in this app's own cache or files folders, or a raster
 * `data:image/` URI under 2 MB; decoded and downsampled to the avatar's pixel size off the main thread.
 * Anything else fails, and the row draws its face instead.
 */
class RosterImageLoader(private val allowedRoots: List<File>) {
  sealed interface Source {
    data class FileSource(val file: File) : Source
    data class DataSource(val bytes: ByteArray) : Source
  }

  private val main = Handler(Looper.getMainLooper())
  private val cache = LruCache<String, Bitmap>(64)

  fun source(uri: String): Source? {
    if (uri.startsWith("file://")) {
      val parsed = Uri.parse(uri)
      val path = parsed.path ?: return null
      if (parsed.pathSegments.contains("..")) return null
      val file = File(path)
      val canonical = try { file.canonicalFile } catch (_: Exception) { return null }
      val inside = allowedRoots.any { root ->
        val base = try { root.canonicalPath } catch (_: Exception) { return@any false }
        canonical.path.startsWith(base + File.separator)
      }
      return if (inside) Source.FileSource(canonical) else null
    }
    if (uri.startsWith("data:image/")) {
      val comma = uri.indexOf(',')
      if (comma < 0) return null
      val header = uri.substring(11, comma).split(";")
      val type = header.firstOrNull()?.lowercase() ?: return null
      if (type !in RASTER_TYPES || "base64" !in header) return null
      val payload = uri.substring(comma + 1)
      if (payload.length > MAX_BYTES * 4 / 3 + 4) return null
      val bytes = try { Base64.decode(payload, Base64.DEFAULT) } catch (_: IllegalArgumentException) { return null }
      return if (bytes.size <= MAX_BYTES) Source.DataSource(bytes) else null
    }
    return null
  }

  fun cached(uri: String, pixelSize: Int): Bitmap? = cache.get("$pixelSize|$uri")

  /** Calls back on the main thread with the bitmap, or null when the URI is refused or does not decode. */
  fun load(uri: String, pixelSize: Int, completion: (Bitmap?) -> Unit) {
    val key = "$pixelSize|$uri"
    cache.get(key)?.let { completion(it); return }
    val source = source(uri)
    if (source == null) {
      completion(null)
      return
    }
    executor.execute {
      val bitmap = decode(source, pixelSize)
      if (bitmap != null) cache.put(key, bitmap)
      main.post { completion(bitmap) }
    }
  }

  companion object {
    const val MAX_BYTES = 2 * 1024 * 1024
    private val RASTER_TYPES = setOf("png", "jpeg", "jpg", "webp", "gif")
    private val executor = Executors.newSingleThreadExecutor { runnable ->
      Thread(runnable, "goat-bot-roster-images").apply { isDaemon = true }
    }

    fun forContext(context: Context) =
      RosterImageLoader(listOfNotNull(context.cacheDir, context.filesDir, context.externalCacheDir))

    fun decode(source: Source, pixelSize: Int): Bitmap? {
      val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
      when (source) {
        is Source.FileSource -> {
          if (!source.file.isFile || source.file.length() > MAX_BYTES) return null
          BitmapFactory.decodeFile(source.file.path, bounds)
        }
        is Source.DataSource -> BitmapFactory.decodeByteArray(source.bytes, 0, source.bytes.size, bounds)
      }
      if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
      var sample = 1
      val target = maxOf(1, pixelSize)
      while (minOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= target) sample *= 2
      val options = BitmapFactory.Options().apply { inSampleSize = sample }
      return when (source) {
        is Source.FileSource -> BitmapFactory.decodeFile(source.file.path, options)
        is Source.DataSource -> BitmapFactory.decodeByteArray(source.bytes, 0, source.bytes.size, options)
      }
    }
  }
}
