package expo.modules.goatcomposereditor

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.util.LruCache
import java.net.URL
import java.util.concurrent.Executors

internal object GoatChipIcons {
  private val images = object : LruCache<String, Bitmap>(8 * 1024 * 1024) {
    override fun sizeOf(key: String, value: Bitmap) = value.allocationByteCount
  }
  private val pending = PendingChipDownloads<(String) -> Unit>(64, 32)
  private val downloads = Executors.newSingleThreadExecutor()
  private val main = Handler(Looper.getMainLooper())

  fun cached(uri: String): Bitmap? = images.get(uri)

  fun trimMemory() = images.evictAll()

  fun load(context: Context, uri: String, onLoaded: (String) -> Unit): Bitmap? =
    images.get(uri) ?: when {
      uri.isEmpty() -> null
      uri.startsWith("http://") || uri.startsWith("https://") -> {
        download(uri, onLoaded)
        null
      }
      else -> decodeLocal(context, uri)?.also { images.put(uri, it) }
    }

  private fun download(uri: String, onLoaded: (String) -> Unit) {
    if (pending.add(uri, onLoaded) != PendingChipDownloads.Result.START) return
    downloads.execute {
      val bitmap = runCatching {
        val connection = URL(uri).openConnection().apply {
          connectTimeout = 10_000
          readTimeout = 10_000
        }
        connection.getInputStream().use(BitmapFactory::decodeStream)
      }.getOrNull()
      main.post {
        val callbacks = pending.remove(uri)
        if (bitmap != null) {
          images.put(uri, bitmap)
          callbacks.forEach { it(uri) }
        }
      }
    }
  }

  private fun decodeLocal(context: Context, uri: String): Bitmap? = runCatching {
    when {
      uri.startsWith("/") -> BitmapFactory.decodeFile(uri)
      uri.startsWith("file:") -> Uri.parse(uri).path?.let(BitmapFactory::decodeFile)
      else -> context.resources.getIdentifier(uri, "drawable", context.packageName)
        .takeIf { it != 0 }
        ?.let { BitmapFactory.decodeResource(context.resources, it) }
    }
  }.getOrNull()
}
