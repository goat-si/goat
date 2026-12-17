package expo.modules.goatpenrs

import expo.modules.goatnativecontrols.PenDirectHintOwnership
import expo.modules.goatpenrs.core.PenChannel
import expo.modules.goatpenrs.core.PenHttpCompletion
import expo.modules.goatpenrs.core.PenHttpFailure
import expo.modules.goatpenrs.core.PenHttpMedia
import expo.modules.goatpenrs.core.defaultPenHttpMediaConfig
import expo.modules.goatpenrs.core.penHttpCompiledRelays
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** HTTP tunnels and media transfers over Pen (L2-B-wire): the Rust HTTP pool, owner generations and media proxy. */
internal val HTTP_MEDIA_SERVICE_GROUP = GoatPenRsServiceGroup(id = "httpMedia", jsName = "HttpMedia", rustVersion = 1)

/**
 * The process's one Rust HTTP service (like Go's process-wide tunnel pool): created by the first request JS sends to
 * Rust, never by cleanup, and kept across JS reloads so their owner generations and routes stay valid.
 */
internal object GoatPenRsHttpMediaHost {
  @Volatile private var service: PenHttpMedia? = null

  @Synchronized
  fun ensure(channel: PenChannel): PenHttpMedia = service ?: run {
    val config = defaultPenHttpMediaConfig(channel)
    // Read only: the store Rust claimed this launch, else the dials use the addresses JS passes.
    val hints = (PenDirectHintOwnership.shared.rustProvider as? GoatPenRustHintProvider)?.cache
    (if (hints != null) PenHttpMedia.newWithDirectHintCache(config, hints) else PenHttpMedia(config)).also { service = it }
  }

  fun existing(): PenHttpMedia? = service
}

/** Settles one JS promise from Rust's completion: the result JSON, or the Go-compatible error code and message. */
internal class GoatPenRsHttpMediaCompletion(private val promise: Promise) : PenHttpCompletion {
  override fun onSuccess(resultJson: String) = promise.resolve(resultJson)
  override fun onFailure(failure: PenHttpFailure) = promise.reject(failure.code, failure.message, null)
}

private fun GoatPenRsModule.httpMediaChannel(): PenChannel =
  if (appContext.applicationContext.packageName.startsWith("si.goat.goat2.mobile.dev")) PenChannel.DEV else PenChannel.RELEASE

/**
 * GoatPenRs.HttpMedia. Requests take the JSON of the options JS builds for Go and return at once (Rust runs them on its
 * own runtime); cleanup calls act only on a service that already exists, so they never start Rust for a launch on Go.
 */
internal fun GoatPenRsModule.httpMediaDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  val module = this@httpMediaDefinition
  Class(HTTP_MEDIA_SERVICE_GROUP.jsName) {
    StaticFunction("version") { HTTP_MEDIA_SERVICE_GROUP.rustVersion }
    StaticFunction("started") { GoatPenRsHttpMediaHost.existing() != null }
    StaticFunction("compiledRelays") { penHttpCompiledRelays(module.httpMediaChannel()) }
    StaticFunction("ownerGeneration") { owner: String ->
      GoatPenRsHttpMediaHost.ensure(module.httpMediaChannel()).ownerGeneration(owner).toDouble()
    }
    StaticAsyncFunction("fetchToSink") { requestJson: String, promise: Promise ->
      GoatPenRsHttpMediaHost.ensure(module.httpMediaChannel()).fetchToSink(requestJson, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticAsyncFunction("upload") { requestJson: String, promise: Promise ->
      GoatPenRsHttpMediaHost.ensure(module.httpMediaChannel()).upload(requestJson, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticAsyncFunction("registerMediaProxyRoute") { requestJson: String, promise: Promise ->
      GoatPenRsHttpMediaHost.ensure(module.httpMediaChannel())
        .registerMediaProxyRoute(requestJson, GoatPenRsHttpMediaCompletion(promise))
    }
    StaticFunction("unregisterMediaProxyRoute") { routeUrl: String ->
      GoatPenRsHttpMediaHost.existing()?.unregisterMediaProxyRoute(routeUrl)
      Unit
    }
    // Creates the service: a cancel can overtake the queued start of a cold first request, and Rust then remembers it.
    StaticFunction("cancel") { requestId: String ->
      GoatPenRsHttpMediaHost.ensure(module.httpMediaChannel()).cancel(requestId)
    }
    StaticFunction("evict") { GoatPenRsHttpMediaHost.existing()?.evict()?.toDouble() ?: 0.0 }
    // Before a Go socket or pairing dial (L2-E): this key's idle Rust sessions at the node give their phone slots back.
    // Only a running service has any; resolves {"closed":false} without starting one.
    StaticAsyncFunction("closeIdleForNode") { requestJson: String, promise: Promise ->
      val service = GoatPenRsHttpMediaHost.existing()
      if (service == null) {
        promise.resolve("{\"closed\":false}")
      } else {
        service.closeIdleForNode(requestJson, GoatPenRsHttpMediaCompletion(promise))
      }
    }
    // -1: no Rust service in this process, so nothing of the owner runs on Rust.
    StaticFunction("commitOwnerRetirement") { owner: String ->
      GoatPenRsHttpMediaHost.existing()?.commitOwnerRetirement(owner)?.toDouble() ?: -1.0
    }
    StaticFunction("sweepOwner") { owner: String, belowGen: Double ->
      GoatPenRsHttpMediaHost.existing()?.sweepOwner(owner, belowGen.toULong())?.toDouble() ?: 0.0
    }
  }
}
