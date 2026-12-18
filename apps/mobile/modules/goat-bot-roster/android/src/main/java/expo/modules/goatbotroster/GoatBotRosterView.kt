package expo.modules.goatbotroster

import android.annotation.SuppressLint
import android.content.Context
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.botroster.GoatBotRosterCoreView

/** Thin ExpoView host delegating rendering and layout to :goat-bot-roster-core's [GoatBotRosterCoreView]. */
@SuppressLint("ViewConstructor")
open class GoatBotRosterView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onRosterAction by EventDispatcher()
  private val onFirstPopulatedDisplay by EventDispatcher()
  private val onUnsupported by EventDispatcher()

  private val coreView = GoatBotRosterCoreView(context).apply {
    onRosterAction = { payload -> this@GoatBotRosterView.onRosterAction(payload) }
    onFirstPopulatedDisplay = { payload -> this@GoatBotRosterView.onFirstPopulatedDisplay(payload) }
    onUnsupported = { payload -> this@GoatBotRosterView.onUnsupported(payload) }
    onRequestHeight = { heightDp -> shadowNodeProxy.setStyleSize(null, heightDp) }
  }

  init {
    addView(
      coreView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  fun setModelJson(json: String) = coreView.setModelJson(json)
}
