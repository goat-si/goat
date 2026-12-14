package expo.modules.goatthreadfeed

import android.content.Context
import android.text.Spanned
import android.text.style.ClickableSpan
import android.view.MotionEvent
import android.view.ViewConfiguration
import android.widget.TextView
import kotlin.math.abs

/** Leave selection and drag handling to TextView. LinkMovementMethod activates on UP alone. */
internal class FeedLinkTextView(
  context: Context,
  private val slop: Int = ViewConfiguration.get(context).scaledTouchSlop,
) : TextView(context) {
  private var downX = 0f
  private var downY = 0f
  private var pressedLink: ClickableSpan? = null

  init { setTextIsSelectable(true) }

  internal fun resetForPool() {
    pressedLink = null
    text = ""
  }

  private fun linkAt(event: MotionEvent): ClickableSpan? {
    val value = text as? Spanned ?: return null
    val lines = layout ?: return null
    val x = event.x - totalPaddingLeft + scrollX
    val y = event.y - totalPaddingTop + scrollY
    if (y < 0 || y >= lines.height) return null
    val line = lines.getLineForVertical(y.toInt())
    if (x < lines.getLineLeft(line) || x >= lines.getLineRight(line)) return null
    val offset = lines.getOffsetForHorizontal(line, x)
    return value.getSpans(offset, offset, ClickableSpan::class.java).firstOrNull()
  }

  override fun onTouchEvent(event: MotionEvent): Boolean {
    if (event.actionMasked == MotionEvent.ACTION_DOWN) {
      downX = event.x
      downY = event.y
      pressedLink = if (hasSelection()) null else linkAt(event)
    }
    if (event.actionMasked == MotionEvent.ACTION_CANCEL || event.pointerCount != 1 ||
      abs(event.x - downX) > slop || abs(event.y - downY) > slop ||
      event.eventTime - event.downTime >= ViewConfiguration.getLongPressTimeout()) pressedLink = null
    val handled = super.onTouchEvent(event)
    if (event.actionMasked == MotionEvent.ACTION_UP) {
      val link = pressedLink
      pressedLink = null
      if (link != null && linkAt(event) === link && !hasSelection()) {
        link.onClick(this)
        return true
      }
    }
    return handled
  }
}
