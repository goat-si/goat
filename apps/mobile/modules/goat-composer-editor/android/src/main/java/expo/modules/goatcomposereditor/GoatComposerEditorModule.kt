package expo.modules.goatcomposereditor

import android.content.ComponentCallbacks2
import android.content.res.Configuration
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import si.goat.mobile.composereditor.GoatChipIcons
import si.goat.mobile.composereditor.GoatComposerClipboard

class GoatComposerEditorModule : Module() {
  private val memoryCallbacks = object : ComponentCallbacks2 {
    override fun onTrimMemory(level: Int) {
      if (level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) GoatChipIcons.trimMemory()
    }
    override fun onLowMemory() = GoatChipIcons.trimMemory()
    override fun onConfigurationChanged(configuration: Configuration) = Unit
  }

  override fun definition() = ModuleDefinition {
    Name("GoatComposerEditor")
    OnCreate { appContext.applicationContext.registerComponentCallbacks(memoryCallbacks) }
    OnDestroy { appContext.applicationContext.unregisterComponentCallbacks(memoryCallbacks) }

    AsyncFunction("writeContextClipboard") { text: String, fragment: String ->
      GoatComposerClipboard.write(requireNotNull(appContext.reactContext), text, fragment)
    }

    View(GoatComposerEditorView::class) {
      Prop("controlledDocumentJson") { view: GoatComposerEditorView, documentJson: String ->
        view.setControlledDocumentJson(documentJson)
      }
      Prop("themeJson") { view: GoatComposerEditorView, themeJson: String ->
        view.setThemeJson(themeJson)
      }
      Prop("clipboardFragment") { view: GoatComposerEditorView, fragment: String ->
        view.setClipboardFragment(fragment)
      }
      Prop("placeholder") { view: GoatComposerEditorView, placeholder: String ->
        view.setPlaceholder(placeholder)
      }
      Prop("fontFamily") { view: GoatComposerEditorView, fontFamily: String ->
        view.setFontFamily(fontFamily)
      }
      Prop("fontSize") { view: GoatComposerEditorView, fontSize: Double ->
        view.setFontSize(fontSize.toFloat())
      }
      Prop("lineHeight") { view: GoatComposerEditorView, lineHeight: Double ->
        view.setLineHeight(lineHeight.toFloat())
      }
      Prop("contentInsetVertical") { view: GoatComposerEditorView, contentInsetVertical: Double ->
        view.setContentInsetVertical(contentInsetVertical.toInt())
      }

      Prop("singleLineCentered") { view: GoatComposerEditorView, singleLineCentered: Boolean ->
        view.setSingleLineCentered(singleLineCentered)
      }
      Prop("editable") { view: GoatComposerEditorView, editable: Boolean ->
        view.setEditable(editable)
      }
      Prop("readOnly") { view: GoatComposerEditorView, readOnly: Boolean ->
        view.setReadOnly(readOnly)
      }
      Prop("scrollEnabled") { view: GoatComposerEditorView, scrollEnabled: Boolean ->
        view.setScrollEnabled(scrollEnabled)
      }
      Prop("autoFocus") { view: GoatComposerEditorView, autoFocus: Boolean ->
        view.setAutoFocus(autoFocus)
      }
      Prop("autoCorrect") { view: GoatComposerEditorView, autoCorrect: Boolean ->
        view.setAutoCorrect(autoCorrect)
      }
      Prop("spellCheck") { view: GoatComposerEditorView, spellCheck: Boolean ->
        view.setSpellCheck(spellCheck)
      }
      Prop("textPasteThresholdBytes") { view: GoatComposerEditorView, threshold: Int ->
        view.setTextPasteThresholdBytes(threshold)
      }
      Prop("textPasteThresholdLines") { view: GoatComposerEditorView, threshold: Int ->
        view.setTextPasteThresholdLines(threshold)
      }
      Prop("maxInputChars") { view: GoatComposerEditorView, maxInputChars: Int ->
        view.setMaxInputChars(maxInputChars)
      }

      Events(
        "onComposerChange",
        "onComposerSelectionChange",
        "onComposerFocus",
        "onComposerBlur",
        "onComposerPasteImages",
        "onComposerContextPress",
        "onComposerPasteContext",
        "onComposerPasteText",
        "onComposerContentSizeChange",
      )

      AsyncFunction("focus") { view: GoatComposerEditorView ->
        view.focusEditor()
      }
      AsyncFunction("blur") { view: GoatComposerEditorView ->
        view.blurEditor()
      }
      AsyncFunction("setSelection") { view: GoatComposerEditorView, start: Int, end: Int ->
        view.setSelection(start, end)
      }
    }
  }
}
