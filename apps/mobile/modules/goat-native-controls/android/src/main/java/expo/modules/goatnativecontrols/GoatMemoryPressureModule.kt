package expo.modules.goatnativecontrols

import android.content.ComponentCallbacks2
import android.content.Context
import android.content.res.Configuration
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

/**
 * Forwards Android memory pressure to JS (PERF-P1-06): React Native's AppState emits memoryWarning
 * on iOS only. UI_HIDDEN (the app just went to the background) is not pressure and is not sent.
 */
class GoatMemoryPressureModule : Module() {
  private var registeredWith: Context? = null

  private val callbacks = object : ComponentCallbacks2 {
    override fun onTrimMemory(level: Int) {
      if (level == ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN) return
      if (level < ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) return
      sendEvent(EVENT, mapOf("level" to level))
    }

    override fun onLowMemory() {
      sendEvent(EVENT, mapOf("level" to ComponentCallbacks2.TRIM_MEMORY_COMPLETE))
    }

    override fun onConfigurationChanged(newConfig: Configuration) = Unit
  }

  override fun definition() = ModuleDefinition {
    Name("GoatMemoryPressure")
    Events(EVENT)

    OnStartObserving(EVENT) {
      if (registeredWith != null) return@OnStartObserving
      val context = appContext.reactContext?.applicationContext ?: return@OnStartObserving
      context.registerComponentCallbacks(callbacks)
      registeredWith = context
    }

    OnStopObserving(EVENT) { unregister() }

    OnDestroy { unregister() }
  }

  private fun unregister() {
    registeredWith?.unregisterComponentCallbacks(callbacks)
    registeredWith = null
  }

  private companion object {
    const val EVENT = "onMemoryPressure"
  }
}

