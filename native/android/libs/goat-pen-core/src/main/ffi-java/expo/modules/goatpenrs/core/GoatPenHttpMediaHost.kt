package expo.modules.goatpenrs.core

import si.goat.mobile.platform.PenDirectHintOwnership
import java.lang.ref.WeakReference

/** Event name emitted for throttled upload progress updates. */
const val PEN_HTTP_UPLOAD_PROGRESS_EVENT = "onPenHttpUploadProgress"

/**
 * The process's one Rust HTTP service: created by the first request sent to Rust, never by cleanup,
 * and kept across UI reloads so owner generations and routes stay valid.
 */
object GoatPenHttpMediaHost {
  @Volatile private var service: PenHttpMedia? = null

  @Synchronized
  fun ensure(channel: PenChannel): PenHttpMedia = service ?: run {
    val config = defaultPenHttpMediaConfig(channel)
    val hints = (PenDirectHintOwnership.shared.rustProvider as? GoatPenRustHintProvider)?.cache
    (if (hints != null) PenHttpMedia.newWithDirectHintCache(config, hints) else PenHttpMedia(config)).also { service = it }
  }

  fun existing(): PenHttpMedia? = service
}

/**
 * Forwards throttled upload progress callbacks from Rust to a host event callback.
 *
 * Use [weak] when forwarding into a reloadable host (such as an Expo module) so an in-flight Rust
 * upload cannot retain the host across reloads or teardown.
 */
class GoatPenHttpUploadProgress(
  private val requestId: String,
  private val emit: (String, Map<String, Any?>) -> Unit,
) : PenHttpUploadProgress {
  override fun onProgress(bytesSent: ULong, totalBytes: ULong) {
    emit(
      PEN_HTTP_UPLOAD_PROGRESS_EVENT,
      mapOf(
        "requestId" to requestId,
        "bytesSent" to bytesSent.toDouble(),
        "totalBytes" to totalBytes.toDouble(),
      ),
    )
  }

  companion object {
    fun <T : Any> weak(
      requestId: String,
      target: T,
      emit: (T, String, Map<String, Any?>) -> Unit,
    ): GoatPenHttpUploadProgress {
      val ref = WeakReference(target)
      return GoatPenHttpUploadProgress(requestId) { name, body ->
        ref.get()?.let { emit(it, name, body) }
      }
    }
  }
}
