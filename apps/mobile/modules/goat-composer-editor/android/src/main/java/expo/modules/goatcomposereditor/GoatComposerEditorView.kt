package expo.modules.goatcomposereditor

import android.annotation.SuppressLint
import android.content.Context
import android.view.ViewGroup
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.EventDispatcher
import expo.modules.kotlin.views.ExpoView
import si.goat.mobile.composereditor.GoatComposerEditorCoreView

/** Thin ExpoView host delegating IME, chips, and clipboard handling to :goat-composer-editor-core. */
@SuppressLint("ViewConstructor")
class GoatComposerEditorView(context: Context, appContext: AppContext) : ExpoView(context, appContext) {
  override val shouldUseAndroidLayout = true

  private val onComposerChange by EventDispatcher()
  private val onComposerSelectionChange by EventDispatcher()
  private val onComposerFocus by EventDispatcher()
  private val onComposerBlur by EventDispatcher()
  private val onComposerPasteImages by EventDispatcher()
  private val onComposerContextPress by EventDispatcher()
  private val onComposerPasteContext by EventDispatcher()
  private val onComposerPasteText by EventDispatcher()
  private val onComposerContentSizeChange by EventDispatcher()

  private val coreView = GoatComposerEditorCoreView(context) { appContext.currentActivity }.apply {
    onComposerChange = { payload -> this@GoatComposerEditorView.onComposerChange(payload) }
    onComposerSelectionChange = { payload -> this@GoatComposerEditorView.onComposerSelectionChange(payload) }
    onComposerFocus = { payload -> this@GoatComposerEditorView.onComposerFocus(payload) }
    onComposerBlur = { payload -> this@GoatComposerEditorView.onComposerBlur(payload) }
    onComposerPasteImages = { payload -> this@GoatComposerEditorView.onComposerPasteImages(payload) }
    onComposerContextPress = { payload -> this@GoatComposerEditorView.onComposerContextPress(payload) }
    onComposerPasteContext = { payload -> this@GoatComposerEditorView.onComposerPasteContext(payload) }
    onComposerPasteText = { payload -> this@GoatComposerEditorView.onComposerPasteText(payload) }
    onComposerContentSizeChange = { payload -> this@GoatComposerEditorView.onComposerContentSizeChange(payload) }
  }

  init {
    addView(
      coreView,
      LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
    )
  }

  fun setControlledDocumentJson(documentJson: String) = coreView.setControlledDocumentJson(documentJson)
  fun setThemeJson(themeJson: String) = coreView.setThemeJson(themeJson)
  fun setClipboardFragment(fragment: String) = coreView.setClipboardFragment(fragment)
  fun setPlaceholder(placeholder: String) = coreView.setPlaceholder(placeholder)
  fun setFontFamily(fontFamily: String) = coreView.setFontFamily(fontFamily)
  fun setFontSize(fontSize: Float) = coreView.setFontSize(fontSize)
  fun setLineHeight(lineHeight: Float) = coreView.setLineHeight(lineHeight)
  fun setContentInsetVertical(contentInsetVertical: Int) = coreView.setContentInsetVertical(contentInsetVertical)
  fun setSingleLineCentered(singleLineCentered: Boolean) = coreView.setSingleLineCentered(singleLineCentered)
  fun setEditable(editable: Boolean) = coreView.setEditable(editable)
  fun setReadOnly(readOnly: Boolean) = coreView.setReadOnly(readOnly)
  fun setScrollEnabled(scrollEnabled: Boolean) = coreView.setScrollEnabled(scrollEnabled)
  fun setAutoFocus(autoFocus: Boolean) = coreView.setAutoFocus(autoFocus)
  fun setAutoCorrect(autoCorrect: Boolean) = coreView.setAutoCorrect(autoCorrect)
  fun setSpellCheck(spellCheck: Boolean) = coreView.setSpellCheck(spellCheck)
  fun setTextPasteThresholdBytes(threshold: Int) = coreView.setTextPasteThresholdBytes(threshold)
  fun setTextPasteThresholdLines(threshold: Int) = coreView.setTextPasteThresholdLines(threshold)
  fun setMaxInputChars(maxInputChars: Int) = coreView.setMaxInputChars(maxInputChars)
  fun focusEditor() = coreView.focusEditor()
  fun blurEditor() = coreView.blurEditor()
  fun setSelection(start: Int, end: Int) = coreView.setSelection(start, end)
}
