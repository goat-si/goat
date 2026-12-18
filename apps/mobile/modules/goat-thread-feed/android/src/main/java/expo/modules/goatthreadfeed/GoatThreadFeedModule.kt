package expo.modules.goatthreadfeed

import com.facebook.react.bridge.ReadableMap
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import expo.modules.kotlin.types.Either
import si.goat.mobile.threadfeed.FeedReducerRegistry

private val THREAD_FEED_EVENTS = arrayOf(
  "onHistoryEdge",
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
  "onVisibleRangeChange",
  "onBackgroundTap",
  "onRowAction",
)

class GoatThreadFeedModule : Module() {
  override fun definition() = ModuleDefinition {
    Name("GoatThreadFeed")
    Constants("historyRevision" to 1, "visibleRangeRevision" to 1, "structuredBatch" to true)

    Function("isBackendAvailable") {
      FeedReducerRegistry.isAvailable
    }

    View(GoatThreadFeedView::class) {
      Prop("themeJson") { view: GoatThreadFeedView, json: String -> view.setThemeJson(json) }
      Prop("contentInsetTop") { view: GoatThreadFeedView, value: Double ->
        view.setContentInsets(top = (value * view.resources.displayMetrics.density).toInt())
      }
      Prop("contentInsetBottom") { view: GoatThreadFeedView, value: Double ->
        view.setContentInsets(bottom = (value * view.resources.displayMetrics.density).toInt())
      }
      Prop("contentPaddingLeft") { view: GoatThreadFeedView, value: Double ->
        view.setContentPadding(left = (value * view.resources.displayMetrics.density).toInt())
      }
      Prop("contentPaddingRight") { view: GoatThreadFeedView, value: Double ->
        view.setContentPadding(right = (value * view.resources.displayMetrics.density).toInt())
      }
      Prop("keyboardDismissMode") { view: GoatThreadFeedView, mode: String -> view.setKeyboardDismissMode(mode) }
      Prop("keyboardLiftMode") { view: GoatThreadFeedView, mode: String -> view.setKeyboardLiftMode(mode) }

      Prop("historyMode") { view: GoatThreadFeedView, mode: String -> view.historyMode = mode }
      AsyncFunction("prepareForHistory") { view: GoatThreadFeedView -> view.prepareForHistory() }
      Events(*THREAD_FEED_EVENTS)

      // Batches arrive as structured ReadableMap directly (preserving nested nulls like afterId: null
      // without Expo Map<String, Any?> crash and without JSON.stringify on the hot path) or legacy
      // JSON strings from pre-refactor OTA bundles; reduction runs off the main thread in Rust.
      AsyncFunction("applyRowBatch") { view: GoatThreadFeedView, payload: Either<String, ReadableMap>, promise: Promise ->
        val resolve: (Map<String, Any>) -> Unit = { result -> promise.resolve(result) }
        val reject: (String, String) -> Unit = { code, message -> promise.reject(code, message, null) }
        when {
          payload.`is`(String::class) -> view.applyRowBatch(payload.first(), resolve, reject)
          payload.`is`(ReadableMap::class) -> view.applyRowBatch(payload.second(), resolve, reject)
          else -> promise.reject("ERR_FEED_INVALID_PAYLOAD", "GoatThreadFeed expected structured batch map or JSON string", null)
        }
      }
      AsyncFunction("scrollToBottom") { view: GoatThreadFeedView, _: Boolean -> view.scrollToBottom() }
      AsyncFunction("scrollToRow") { view: GoatThreadFeedView, rowId: String, position: String, _: Boolean ->
        view.scrollToRow(rowId, position)
      }
      AsyncFunction("evaluateInWebView") { view: GoatThreadFeedView, rowId: String, script: String, promise: Promise ->
        view.evaluateInWebView(rowId, script) { ok -> promise.resolve(ok) }
      }

      OnViewDestroys { view: GoatThreadFeedView -> view.cleanup() }
    }
  }
}
