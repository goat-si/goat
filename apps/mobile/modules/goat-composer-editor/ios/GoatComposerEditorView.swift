import ExpoModulesCore
import UIKit

/// Thin ExpoView adapter hosting `GoatComposerEditorCoreView` (from `GoatMobileKit`) for React Native.
public final class GoatComposerEditorView: ExpoView {
  let onComposerChange = EventDispatcher()
  let onComposerSelectionChange = EventDispatcher()
  let onComposerFocus = EventDispatcher()
  let onComposerBlur = EventDispatcher()
  let onComposerSubmit = EventDispatcher()
  let onComposerPasteImages = EventDispatcher()
  let onComposerContextPress = EventDispatcher()
  let onComposerPasteContext = EventDispatcher()
  let onComposerPasteText = EventDispatcher()
  let onComposerContentSizeChange = EventDispatcher()

  let core = GoatComposerEditorCoreView()

  public required init(appContext: AppContext? = nil) {
    super.init(appContext: appContext)
    clipsToBounds = true
    addSubview(core)
    core.onComposerChange = { [weak self] payload in self?.onComposerChange(payload) }
    core.onComposerSelectionChange = { [weak self] payload in self?.onComposerSelectionChange(payload) }
    core.onComposerFocus = { [weak self] in self?.onComposerFocus([:]) }
    core.onComposerBlur = { [weak self] in self?.onComposerBlur([:]) }
    core.onComposerSubmit = { [weak self] payload in self?.onComposerSubmit(payload) }
    core.onComposerPasteImages = { [weak self] payload in self?.onComposerPasteImages(payload) }
    core.onComposerContextPress = { [weak self] payload in self?.onComposerContextPress(payload) }
    core.onComposerPasteContext = { [weak self] payload in self?.onComposerPasteContext(payload) }
    core.onComposerPasteText = { [weak self] payload in self?.onComposerPasteText(payload) }
    core.onComposerContentSizeChange = { [weak self] payload in self?.onComposerContentSizeChange(payload) }
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    if core.frame != bounds {
      core.frame = bounds
    }
    core.layoutIfNeeded()
  }

  func setClipboardFragment(_ fragment: String) { core.setClipboardFragment(fragment) }
  func setControlledDocumentJson(_ documentJson: String) { core.setControlledDocumentJson(documentJson) }
  func setThemeJson(_ themeJson: String) { core.setThemeJson(themeJson) }
  func setPlaceholder(_ placeholder: String) { core.setPlaceholder(placeholder) }
  func setFontFamily(_ fontFamily: String) { core.setFontFamily(fontFamily) }
  func setFontSize(_ fontSize: CGFloat) { core.setFontSize(fontSize) }
  func setLineHeight(_ lineHeight: CGFloat) { core.setLineHeight(lineHeight) }
  func setContentInsetVertical(_ contentInsetVertical: CGFloat) { core.setContentInsetVertical(contentInsetVertical) }
  func setEditable(_ editable: Bool) { core.setEditable(editable) }
  func setReadOnly(_ readOnly: Bool) { core.setReadOnly(readOnly) }
  func setScrollEnabled(_ scrollEnabled: Bool) { core.setScrollEnabled(scrollEnabled) }
  func setAutoFocus(_ autoFocus: Bool) { core.setAutoFocus(autoFocus) }
  func setAutoCorrect(_ autoCorrect: Bool) { core.setAutoCorrect(autoCorrect) }
  func setSpellCheck(_ spellCheck: Bool) { core.setSpellCheck(spellCheck) }
  func setEnterBehavior(_ behavior: String) { core.setEnterBehavior(behavior) }
  func setSubmitTitle(_ title: String) { core.setSubmitTitle(title) }
  func setAlternateSubmitTitle(_ title: String) { core.setAlternateSubmitTitle(title) }
  func setTextPasteThresholdBytes(_ threshold: Int) { core.setTextPasteThresholdBytes(threshold) }
  func setTextPasteThresholdLines(_ threshold: Int) { core.setTextPasteThresholdLines(threshold) }
  func setMaxInputChars(_ maxInputChars: Int) { core.setMaxInputChars(maxInputChars) }
  func focusEditor() { core.focusEditor() }
  func blurEditor() { core.blurEditor() }
  func setSelection(start: Int, end: Int) { core.setSelection(start: start, end: end) }
}
