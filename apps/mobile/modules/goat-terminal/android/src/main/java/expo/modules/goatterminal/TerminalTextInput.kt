package expo.modules.goatterminal

import android.content.Context
import android.text.Editable
import android.text.Spannable
import android.text.SpanWatcher
import android.text.Spanned
import android.text.TextWatcher
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputConnectionWrapper
import android.view.inputmethod.InputMethodManager
import android.widget.EditText

/**
 * Keeps the PTY in step with the hidden field the software keyboard types into.
 *
 * Korean, Japanese and Chinese keyboards compose in place: Gboard rewrites its composing
 * region (ㅎ, then 하, then 한) before it commits. Each edit reaches the PTY as one DEL per
 * code point it must lose followed by the new tail, so the shell line always matches the
 * field. Mirrors iOS `TerminalTextInputMirror` in `TerminalTextInputMirror.swift`.
 */
internal class TerminalTextInputMirror {
  /** Field text the PTY already holds. */
  var mirrored: String = ""
    private set

  /** The field now reads [text]; returns the bytes that bring the PTY to the same text. */
  fun update(text: String): String {
    val old = mirrored.codePoints().toArray()
    val new = text.codePoints().toArray()
    var common = 0
    while (common < old.size && common < new.size && old[common] == new[common]) common += 1
    mirrored = text
    val output = StringBuilder()
    repeat(old.size - common) { output.append(DELETE) }
    for (index in common until new.size) output.appendCodePoint(new[index])
    return output.toString()
  }

  /** The field was cleared without the PTY changing. */
  fun reset() {
    mirrored = ""
  }

  companion object {
    const val DELETE = "\u007F"
  }
}

/**
 * Mirrors [field] to the PTY and clears it once nothing is composing, so committed text never
 * piles up. The clear waits for the keyboard's batch edit to finish: clearing between Gboard's
 * commit and its next composing region would detach that region.
 * finishComposingText() drops the composing span without editing the text, so the clear is also
 * scheduled when a span leaves the field.
 */
internal class TerminalTextInputWatcher(
  private val field: EditText,
  private val isReadOnly: () -> Boolean,
  private val emit: (String) -> Unit,
) : TextWatcher {
  private val mirror = TerminalTextInputMirror()
  private var resetting = false
  private var clearPosted = false
  private val spanWatcher = object : SpanWatcher {
    override fun onSpanAdded(text: Spannable, what: Any, start: Int, end: Int) = Unit

    override fun onSpanChanged(
      text: Spannable,
      what: Any,
      ostart: Int,
      oend: Int,
      nstart: Int,
      nend: Int,
    ) = Unit

    override fun onSpanRemoved(text: Spannable, what: Any, start: Int, end: Int) {
      if (!resetting) scheduleClear()
    }
  }

  init {
    field.text?.let(::watchSpans)
  }

  override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit

  override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = Unit

  override fun afterTextChanged(editable: Editable?) {
    if (resetting || editable == null) return
    watchSpans(editable)
    val output = mirror.update(editable.toString())
    if (output.isNotEmpty() && !isReadOnly()) emit(output)
    scheduleClear()
  }

  private fun scheduleClear() {
    val editable = field.text ?: return
    if (clearPosted || editable.isEmpty() || isComposing(editable)) return
    clearPosted = true
    field.post {
      clearPosted = false
      val current = field.text
      if (current != null && current.isNotEmpty() && !isComposing(current)) reset()
    }
  }

  /** The field's Editable is replaced only by setText; watch whichever one it holds now. */
  private fun watchSpans(editable: Editable) {
    if (editable.getSpans(0, editable.length, spanWatcher.javaClass).isNotEmpty()) return
    editable.setSpan(spanWatcher, 0, editable.length, Spanned.SPAN_INCLUSIVE_INCLUSIVE)
  }

  /**
   * Clears the field without sending anything: Return, a hardware key or a new terminal moved
   * the shell line.
   */
  fun reset() {
    val editable = field.text ?: return
    val wasComposing = isComposing(editable)
    resetting = true
    try {
      editable.clear()
    } finally {
      resetting = false
    }
    mirror.reset()
    if (wasComposing) {
      val inputMethodManager =
        field.context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
      inputMethodManager?.restartInput(field)
    }
  }

  /**
   * Committed text leaves the field once the keyboard is done with it, so a soft Backspace may
   * ask to delete text the field no longer holds; that part is sent as DEL. Text still in the
   * field is deleted normally and reaches the PTY through the mirror.
   */
  fun wrap(connection: InputConnection): InputConnection =
    object : InputConnectionWrapper(connection, true) {
      override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
        val missing = beforeLength - textBeforeCursor().length
        val handled = super.deleteSurroundingText(beforeLength, afterLength)
        sendMissingDeletes(missing)
        return handled
      }

      override fun deleteSurroundingTextInCodePoints(beforeLength: Int, afterLength: Int): Boolean {
        val before = textBeforeCursor()
        val missing = beforeLength - before.codePointCount(0, before.length)
        val handled = super.deleteSurroundingTextInCodePoints(beforeLength, afterLength)
        sendMissingDeletes(missing)
        return handled
      }
    }

  private fun textBeforeCursor(): String {
    val text = field.text ?: return ""
    val cursor = field.selectionStart.coerceIn(0, text.length)
    return text.substring(0, cursor)
  }

  private fun sendMissingDeletes(missing: Int) {
    if (missing > 0 && !isReadOnly()) emit(TerminalTextInputMirror.DELETE.repeat(missing))
  }

  private fun isComposing(text: CharSequence): Boolean {
    val spannable = text as? Spannable ?: return false
    return BaseInputConnection.getComposingSpanStart(spannable) >= 0
  }
}
