package expo.modules.goatreviewdiff

import android.annotation.SuppressLint
import android.content.Context
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.reviewdiff.GoatReviewDiffCoreView

/** Thin ExpoView host delegating diff rendering and hit-testing to :goat-review-diff-core. */
@SuppressLint("ViewConstructor")
class GoatReviewDiffView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onDebug by EventDispatcher()
  private val onVisibleFileChange by EventDispatcher()
  private val onToggleFile by EventDispatcher()
  private val onToggleViewedFile by EventDispatcher()
  private val onPressLine by EventDispatcher()
  private val onToggleComment by EventDispatcher()
  private val onPressNotice by EventDispatcher()

  private val coreView = GoatReviewDiffCoreView(context).apply {
    onDebug = { payload -> this@GoatReviewDiffView.onDebug(payload) }
    onVisibleFileChange = { payload -> this@GoatReviewDiffView.onVisibleFileChange(payload) }
    onToggleFile = { payload -> this@GoatReviewDiffView.onToggleFile(payload) }
    onToggleViewedFile = { payload -> this@GoatReviewDiffView.onToggleViewedFile(payload) }
    onPressLine = { payload -> this@GoatReviewDiffView.onPressLine(payload) }
    onToggleComment = { payload -> this@GoatReviewDiffView.onToggleComment(payload) }
    onPressNotice = { payload -> this@GoatReviewDiffView.onPressNotice(payload) }
  }

  init {
    addView(
      coreView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  fun setTokensResetKey(tokensResetKey: String) = coreView.setTokensResetKey(tokensResetKey)
  fun setContentResetKey(contentResetKey: String) = coreView.setContentResetKey(contentResetKey)
  fun setCollapsedFileIdsJson(collapsedFileIdsJson: String) = coreView.setCollapsedFileIdsJson(collapsedFileIdsJson)
  fun setViewedFileIdsJson(viewedFileIdsJson: String) = coreView.setViewedFileIdsJson(viewedFileIdsJson)
  fun setSelectedRowIdsJson(selectedRowIdsJson: String) = coreView.setSelectedRowIdsJson(selectedRowIdsJson)
  fun setCollapsedCommentIdsJson(collapsedCommentIdsJson: String) = coreView.setCollapsedCommentIdsJson(collapsedCommentIdsJson)
  fun setAppearanceScheme(appearanceScheme: String) = coreView.setAppearanceScheme(appearanceScheme)
  fun setThemeJson(themeJson: String) = coreView.setThemeJson(themeJson)
  fun setStyleJson(styleJson: String) = coreView.setStyleJson(styleJson)
  fun setRowHeight(rowHeight: Float) = coreView.setRowHeight(rowHeight)
  fun setContentInsetTop(value: Float) = coreView.setContentInsetTop(value)
  fun setContentInsetBottom(value: Float) = coreView.setContentInsetBottom(value)
  fun setScrollEnabled(enabled: Boolean) = coreView.setScrollEnabled(enabled)
  fun setInitialRowIndex(initialRowIndex: Double) = coreView.setInitialRowIndex(initialRowIndex)
  fun setInitialFileId(fileId: String) = coreView.setInitialFileId(fileId)
  fun scrollToFile(fileId: String, animated: Boolean) = coreView.scrollToFile(fileId, animated)
  fun scrollToTop(animated: Boolean) = coreView.scrollToTop(animated)
  fun setRowsJson(rowsJson: String) = coreView.setRowsJson(rowsJson)
  fun setTokensJson(tokensJson: String) = coreView.setTokensJson(tokensJson)
  fun setTokensPatchJson(tokensPatchJson: String, onDone: (Boolean) -> Unit) =
    coreView.setTokensPatchJson(tokensPatchJson, onDone)
  fun cleanup() = coreView.cleanup()
}
