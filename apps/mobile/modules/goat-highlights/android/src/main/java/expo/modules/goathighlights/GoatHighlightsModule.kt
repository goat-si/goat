package expo.modules.goathighlights

import android.content.ComponentCallbacks2
import android.content.Context
import android.content.res.Configuration
import expo.modules.kotlin.jni.ArrayBuffer
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

/** Thin Expo adapter over :goat-highlights-core's [HighlightsNative] JNI bridge. */
class GoatHighlightsModule : Module() {
  private var registeredContext: Context? = null
  private val memoryCallbacks = object : ComponentCallbacks2 {
    override fun onTrimMemory(level: Int) {
      if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) {
        HighlightsNative.trimMemory()
      }
    }

    override fun onConfigurationChanged(newConfig: Configuration) = Unit

    @Deprecated("Deprecated in Java")
    override fun onLowMemory() {
      HighlightsNative.trimMemory()
    }
  }

  override fun definition() = ModuleDefinition {
    Name("GoatHighlights")

    OnCreate {
      val context = appContext.reactContext?.applicationContext
      if (context != null) {
        context.registerComponentCallbacks(memoryCallbacks)
        registeredContext = context
      }
    }

    OnDestroy {
      registeredContext?.unregisterComponentCallbacks(memoryCallbacks)
      registeredContext = null
      HighlightsNative.trimMemory()
    }

    Function("tokenize") { source: String, language: Int ->
      HighlightsNative.tokenize(source, language)?.let { ArrayBuffer(it) }
    }

    Function("trimMemory") {
      HighlightsNative.trimMemory()
    }
  }
}
