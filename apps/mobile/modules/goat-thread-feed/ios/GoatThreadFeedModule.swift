import ExpoModulesCore

public class GoatThreadFeedModule: Module {
  public func definition() -> ModuleDefinition {
    Name("GoatThreadFeed")
    Constants(["historyRevision": 1])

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

      // Batches are JSON strings through an async call: a Fabric prop would be compared on the main
      // thread, and parsing happens on the view's decode queue.
      AsyncFunction("applyRowBatch") { (view: GoatThreadFeedView, batchJson: String, promise: Promise) in
        view.applyRowBatch(batchJson) { result in promise.resolve(result) }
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
