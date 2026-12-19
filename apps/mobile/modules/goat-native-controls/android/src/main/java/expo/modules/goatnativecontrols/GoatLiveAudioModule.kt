package expo.modules.goatnativecontrols

import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import si.goat.mobile.platform.GoatLiveAudioController
import si.goat.mobile.platform.LiveAudioCompletion

/** Thin Expo adapter delegating serialized live audio capture and TTS to :goat-platform-core. */
class GoatLiveAudioModule : Module() {
  private val controller = GoatLiveAudioController { payload ->
    sendEvent("onLiveAudio", payload)
  }

  override fun definition() = ModuleDefinition {
    Name("GoatLiveAudio")
    Events("onLiveAudio")
    AsyncFunction("capture") { id: String ->
      controller.captureOnQueue(requireNotNull(appContext.reactContext), id)
    }.runOnQueue(controller.audioScope)
    AsyncFunction("speak") { id: String, text: String, locale: String, promise: Promise ->
      controller.speakOnQueue(
        requireNotNull(appContext.reactContext),
        id,
        text,
        locale,
        object : LiveAudioCompletion {
          override fun onComplete() = promise.resolve(null)
          override fun onError(code: String, message: String) = promise.reject(code, message, null)
        },
      )
    }.runOnQueue(controller.audioScope)
    AsyncFunction("stop") { id: String ->
      controller.stopOnQueue(id)
    }.runOnQueue(controller.audioScope)
    OnActivityEntersBackground { controller.onEnterBackground() }
    OnActivityEntersForeground { controller.onEnterForeground() }
    OnDestroy { controller.destroy() }
  }
}
