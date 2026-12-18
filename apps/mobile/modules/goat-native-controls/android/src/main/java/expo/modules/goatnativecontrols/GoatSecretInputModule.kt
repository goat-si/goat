package expo.modules.goatnativecontrols

import android.annotation.SuppressLint
import android.content.Context
import android.util.TypedValue
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.platform.GoatSecretInputCoreView

class GoatSecretInputModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatSecretInput")

    // Authoritative synchronous window-focus snapshot so JS cold-starts that boot while
    // unfocused (e.g. notification shade or split-screen) start unarmed until focus returns.
    Function("hasWindowFocus") {
      appContext.currentActivity?.hasWindowFocus() ?: false
    }

    View(GoatSecretInputView::class) {
      Prop("value") { view: GoatSecretInputView, value: String -> view.setValue(value) }
      Prop("placeholder") { view: GoatSecretInputView, value: String -> view.input.hint = value }
      // Not "accessibilityLabel": React Native applies that to the outer view, not the EditText.
      Prop("inputLabel") { view: GoatSecretInputView, value: String -> view.input.contentDescription = value }
      Prop("textColor") { view: GoatSecretInputView, value: Int -> view.input.setTextColor(value) }
      Prop("placeholderColor") { view: GoatSecretInputView, value: Int -> view.input.setHintTextColor(value) }
      Prop("cursorColor") { view: GoatSecretInputView, value: Int -> view.setCursorColor(value) }
      Prop("fontSize") { view: GoatSecretInputView, value: Float ->
        view.input.setTextSize(TypedValue.COMPLEX_UNIT_DIP, value)
      }
      Prop("editable") { view: GoatSecretInputView, value: Boolean -> view.input.isEnabled = value }
      Prop("revealed") { view: GoatSecretInputView, value: Boolean -> view.setRevealed(value) }
      Events("onChangeText", "onSubmit", "onInputFocus", "onInputBlur")
    }
  }
}

/** Thin ExpoView host delegating autofill-disabled masked input to :goat-platform-core. */
@SuppressLint("ViewConstructor")
class GoatSecretInputView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onChangeText by EventDispatcher()
  private val onSubmit by EventDispatcher()
  private val onInputFocus by EventDispatcher()
  private val onInputBlur by EventDispatcher()

  private val coreView = GoatSecretInputCoreView(context).apply {
    onChangeText = { value -> this@GoatSecretInputView.onChangeText(mapOf("value" to value)) }
    onSubmit = { value -> this@GoatSecretInputView.onSubmit(mapOf("value" to value)) }
    onInputFocus = { this@GoatSecretInputView.onInputFocus(emptyMap<String, Any>()) }
    onInputBlur = { this@GoatSecretInputView.onInputBlur(emptyMap<String, Any>()) }
  }

  val input get() = coreView.input

  init {
    addView(
      coreView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  fun setValue(value: String) = coreView.setValue(value)
  fun setRevealed(revealed: Boolean) = coreView.setRevealed(revealed)
  fun setCursorColor(color: Int) = coreView.setCursorColor(color)
}
