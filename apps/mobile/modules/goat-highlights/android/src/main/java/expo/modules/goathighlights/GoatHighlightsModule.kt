package expo.modules.goathighlights

import expo.modules.kotlin.jni.ArrayBuffer
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

/** Thin Expo adapter over :goat-highlights-core's [HighlightsNative] JNI bridge. */
class GoatHighlightsModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatHighlights")

    Function("tokenize") { source: String, language: Int ->
      HighlightsNative.tokenize(source, language)?.let { ArrayBuffer(it) }
    }
  }
}
