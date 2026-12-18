package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.GoatPenHttpMediaHost
import expo.modules.goatpenrs.core.GoatPenHttpUploadProgress
import expo.modules.goatpenrs.core.PEN_HTTP_UPLOAD_PROGRESS_EVENT
import expo.modules.goatpenrs.core.PenChannel
import expo.modules.goatpenrs.core.PenHttpCompletion
import expo.modules.goatpenrs.core.PenHttpFailure
import expo.modules.goatpenrs.core.penHttpCompiledRelays
import expo.modules.goatpenrs.core.resolvePenChannel
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** HTTP tunnels and media transfers over Pen (L2-B-wire): thin Expo adapter over :goat-pen-core. */
internal val HTTP_MEDIA_SERVICE_GROUP = GoatPenRsServiceGroup(
  id = "httpMedia",
  jsName = "HttpMedia",
  rustVersion = 1,
  events = listOf(PEN_HTTP_UPLOAD_PROGRESS_EVENT),
)

/** Settles one JS promise from Rust's completion: the result JSON, or the Go-compatible error code and message. */
internal class GoatPenRsHttpMediaCompletion(private val promise: Promise) : PenHttpCompletion {
  override fun onSuccess(resultJson: String) = promise.resolve(resultJson)
  override fun onFailure(failure: PenHttpFailure) = promise.reject(failure.code, failure.message, null)
}

private fun GoatPenRsModule.httpMediaChannel(): PenChannel =
  resolvePenChannel(appContext.applicationContext.packageName)

internal fun GoatPenRsModule.httpMediaDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  val module = this@httpMediaDefinition
  Class(HTTP_MEDIA_SERVICE_GROUP.jsName) {
    StaticFunction("version") { HTTP_MEDIA_SERVICE_GROUP.rustVersion }
    StaticFunction("started") { GoatPenHttpMediaHost.existing() != null }
    StaticFunction("compiledRelays") { penHttpCompiledRelays(module.httpMediaChannel()) }
    StaticFunction("ownerGeneration") { owner: String ->
      GoatPenHttpMediaHost.ensure(module.httpMediaChannel()).ownerGeneration(owner).toDouble()
    }
    StaticAsyncFunction("fetchToSink") { requestJson: String, promise: Promise ->
      GoatPenHttpMediaHost.ensure(module.httpMediaChannel()).fetchToSink(requestJson, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticAsyncFunction("upload") { requestJson: String, promise: Promise ->
      GoatPenHttpMediaHost.ensure(module.httpMediaChannel()).upload(requestJson, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticAsyncFunction("uploadWithProgress") { requestJson: String, requestId: String, promise: Promise ->
      val progress = GoatPenHttpUploadProgress.weak(requestId, module) { target, name, body ->
        target.sendEvent(name, body)
      }
      GoatPenHttpMediaHost.ensure(module.httpMediaChannel())
        .uploadWithProgress(requestJson, progress, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticAsyncFunction("uploadBytes") { requestJson: String, body: ByteArray, requestId: String, promise: Promise ->
      val progress = if (requestId.isEmpty()) {
        null
      } else {
        GoatPenHttpUploadProgress.weak(requestId, module) { target, name, payload ->
          target.sendEvent(name, payload)
        }
      }
      GoatPenHttpMediaHost.ensure(module.httpMediaChannel())
        .uploadBytes(requestJson, body, progress, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticAsyncFunction("registerMediaProxyRoute") { requestJson: String, promise: Promise ->
      GoatPenHttpMediaHost.ensure(module.httpMediaChannel())
        .registerMediaProxyRoute(requestJson, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticFunction("unregisterMediaProxyRoute") { routeUrl: String ->
      GoatPenHttpMediaHost.existing()?.unregisterMediaProxyRoute(routeUrl)
      Unit
    }
    StaticFunction("cancel") { requestId: String ->
      GoatPenHttpMediaHost.ensure(module.httpMediaChannel()).cancel(requestId)
    }
    StaticFunction("evict") { GoatPenHttpMediaHost.existing()?.evict()?.toDouble() ?: 0.0 }
    StaticAsyncFunction("closeIdleForNode") { requestJson: String, promise: Promise ->
      val service = GoatPenHttpMediaHost.existing()
      if (service == null) {
        promise.resolve("{\"closed\":false}")
      } else {
        service.closeIdleForNode(requestJson, GoatPenRsHttpMediaCompletion(promise))
      }
    }
    StaticFunction("commitOwnerRetirement") { owner: String ->
      GoatPenHttpMediaHost.existing()?.commitOwnerRetirement(owner)?.toDouble() ?: -1.0
    }
    StaticFunction("sweepOwner") { owner: String, belowGen: Double ->
      GoatPenHttpMediaHost.existing()?.sweepOwner(owner, belowGen.toULong())?.toDouble() ?: 0.0
    }
  }
}
