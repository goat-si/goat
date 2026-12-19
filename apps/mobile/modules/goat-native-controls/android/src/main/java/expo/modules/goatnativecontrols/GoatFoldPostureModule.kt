package expo.modules.goatnativecontrols

import android.annotation.SuppressLint
import android.content.Context
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.platform.GoatFoldPostureCoreView

class GoatFoldPostureModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatFoldPosture")

    View(GoatFoldPostureView::class) {
      Events("onHingeChange")
    }
  }
}

/** Thin ExpoView host delegating foldable posture tracking to :goat-platform-core. */
@SuppressLint("ViewConstructor")
class GoatFoldPostureView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onHingeChange by EventDispatcher()
  private val coreView = GoatFoldPostureCoreView(context) { appContext.currentActivity }.apply {
    onHingeChange = { payload -> this@GoatFoldPostureView.onHingeChange(payload) }
  }

  init {
    addView(
      coreView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }
}
