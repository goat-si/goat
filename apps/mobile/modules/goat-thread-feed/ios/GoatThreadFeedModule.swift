import ExpoModulesCore

public class GoatThreadFeedModule: Module {
  public func definition() -> ModuleDefinition {
    Name("GoatThreadFeed")
    Constants(["historyRevision": 1, "visibleRangeRevision": 1, "structuredBatch": true])

    OnCreate {
      #if !GOAT_FEED_TEST && canImport(ReactNativeEnrichedMarkdown)
      FeedMathRasterizerRegistry.shared.register(FeedRaTeXMathRasterizer.shared)
      #endif
    }

    Function("isBackendAvailable") { () -> Bool in
      FeedReducerRegistry.shared.isAvailable
    }

    View(GoatThreadFeedView.self) {
      Prop("themeJson") { (view: GoatThreadFeedView, json: String) in
        view.setThemeJson(json)
      }

      Prop("contentInsetTop") { (view: GoatThreadFeedView, value: Double) in
        view.setContentInsets(top: CGFloat(value))
      }

      Prop("contentInsetBottom") { (view: GoatThreadFeedView, value: Double) in
        view.setContentInsets(bottom: CGFloat(value))
      }

      Prop("contentPaddingLeft") { (view: GoatThreadFeedView, value: Double) in
        view.setContentPadding(left: CGFloat(value))
      }

      Prop("contentPaddingRight") { (view: GoatThreadFeedView, value: Double) in
        view.setContentPadding(right: CGFloat(value))
      }

      Prop("keyboardDismissMode") { (view: GoatThreadFeedView, mode: String) in
        view.setKeyboardDismissMode(mode)
      }

      Prop("keyboardLiftMode") { (view: GoatThreadFeedView, mode: String) in
        view.setKeyboardLiftMode(mode)
      }

      Prop("historyMode") { (view: GoatThreadFeedView, mode: String) in
        view.setHistoryMode(mode)
      }
      AsyncFunction("prepareForHistory") { (view: GoatThreadFeedView) -> [String: Any] in
        view.prepareForHistory()
      }

      Events(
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
        "onRowAction"
      )

      // Batches arrive as structured objects directly (no JSON.stringify on the hot path) or legacy
      // JSON strings from pre-refactor OTA bundles; reduction runs off the main thread in Rust.
      AsyncFunction("applyRowBatch") { (view: GoatThreadFeedView, payload: Either<String, [String: Any]>, promise: Promise) in
        if let batchJson: String = payload.get() {
          view.applyRowBatch(
            batchJson,
            resolve: { result in promise.resolve(result) },
            reject: { code, message in promise.reject(code, message) }
          )
        } else if let batchDict: [String: Any] = payload.get() {
          view.applyRowBatch(
            batchDict,
            resolve: { result in promise.resolve(result) },
            reject: { code, message in promise.reject(code, message) }
          )
        } else {
          promise.reject("ERR_FEED_INVALID_PAYLOAD", "GoatThreadFeed expected structured batch object or JSON string")
        }
      }

      AsyncFunction("scrollToBottom") { (view: GoatThreadFeedView, animated: Bool) in
        view.scrollToBottom(animated: animated)
      }

      AsyncFunction("scrollToRow") { (view: GoatThreadFeedView, rowId: String, position: String, animated: Bool) -> Bool in
        view.scrollToRow(rowId, position: position, animated: animated)
      }

      AsyncFunction("evaluateInWebView") { (view: GoatThreadFeedView, rowId: String, script: String, promise: Promise) in
        view.evaluateInWebView(rowId: rowId, script: script) { ok in promise.resolve(ok) }
      }
    }
  }
}
