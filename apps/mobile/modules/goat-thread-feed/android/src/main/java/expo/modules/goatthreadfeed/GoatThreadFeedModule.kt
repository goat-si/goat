package expo.modules.goatthreadfeed

import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

private val THREAD_FEED_EVENTS = arrayOf(
  "onApprovalDecision",
  "onSteer",
  "onOpenThread",
  "onOpenArtifact",
  "onUseArtifactTemplate",
  "onOpenFileLink",
  "onOpenLink",
  "onOpenMedia",
  "onOpenTurnDiff",
  "onCopyCode",
  "onToggleRow",
  "onWebViewMessage",
  "onScrollPositionChange",
)

class GoatThreadFeedModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatThreadFeed")

    View(GoatThreadFeedView::class) {
      Prop("themeJson") { view: GoatThreadFeedView, json: String -> view.setThemeJson(json) }
      Prop("contentInsetTop") { view: GoatThreadFeedView, value: Double ->
        view.setContentInsets(top = (value * view.resources.displayMetrics.density).toInt())
      }
      Prop("contentInsetBottom") { view: GoatThreadFeedView, value: Double ->
        view.setContentInsets(bottom = (value * view.resources.displayMetrics.density).toInt())
      }
      Prop("keyboardDismissMode") { view: GoatThreadFeedView, mode: String -> view.setKeyboardDismissMode(mode) }
      Prop("keyboardLiftMode") { view: GoatThreadFeedView, mode: String -> view.setKeyboardLiftMode(mode) }

      Events(*THREAD_FEED_EVENTS)

      // Batches are JSON strings through an async call (not a prop) and are parsed off the main thread.
      AsyncFunction("applyRowBatch") { view: GoatThreadFeedView, batchJson: String, promise: Promise ->
        view.applyRowBatch(batchJson) { result -> promise.resolve(result) }
      }
      AsyncFunction("scrollToBottom") { view: GoatThreadFeedView, _: Boolean -> view.scrollToBottom() }
      AsyncFunction("evaluateInWebView") { view: GoatThreadFeedView, rowId: String, script: String, promise: Promise ->
        view.evaluateInWebView(rowId, script) { ok -> promise.resolve(ok) }
      }

      OnViewDestroys { view: GoatThreadFeedView -> view.cleanup() }
    }
  }
}
