package expo.modules.goatpenrs.core

import si.goat.mobile.platform.PenDirectHintOwnership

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
