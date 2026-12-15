package expo.modules.goatbotroster

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.Button

/**
 * A pressable area whose children the roster places by hand. One accessibility node (a Button) with the label
 * React Native sent; dims or tints while pressed as the React Native classes did (active:opacity-*,
 * active:bg-row-hover). `testId` is the node's resource id for UI automation.
 */
@SuppressLint("ViewConstructor")
class RosterControl(context: Context) : ViewGroup(context) {
  var pressedAlpha = 1f
  /** Fill while pressed (rows: bg-row-hover); null dims with pressedAlpha instead. */
  var pressedFill: Int? = null
  /** Fill at rest (pills: bg-grouped-card); 0 for none. */
  var restingFill = 0
    set(value) {
      field = value
      if (!isPressed) fill.setColor(value)
    }
  var restingAlpha = 1f
    set(value) {
      field = value
      if (!isPressed) alpha = value
    }
  /**
   * Extra touch area around the visual frame in px (React Native hitSlop): the roster lays this control out
   * that much larger on every side, and the fill and children sit inset by it.
   */
  var hitSlop = 0
  var testId: String? = null
  var onTap: (() -> Unit)? = null
  val frames = HashMap<View, Rect>()
  val fill = GradientDrawable()

  init {
    isClickable = true
    isFocusable = true
    clipChildren = false
    importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_YES
    setWillNotDraw(false)
    setOnClickListener { onTap?.invoke() }
  }

  fun place(child: View, left: Int, top: Int, width: Int, height: Int) {
    if (child.parent !== this) addView(child)
    child.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    frames[child] = Rect(left, top, left + width, top + height)
  }

  override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
    for ((child, frame) in frames) {
      child.measure(
        MeasureSpec.makeMeasureSpec(frame.width(), MeasureSpec.EXACTLY),
        MeasureSpec.makeMeasureSpec(frame.height(), MeasureSpec.EXACTLY),
      )
    }
    setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), MeasureSpec.getSize(heightMeasureSpec))
  }

  override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
    for ((child, frame) in frames) {
      child.layout(frame.left + hitSlop, frame.top + hitSlop, frame.right + hitSlop, frame.bottom + hitSlop)
    }
  }

  override fun drawableStateChanged() {
    super.drawableStateChanged()
    val tint = pressedFill
    if (tint != null) {
      fill.setColor(if (isPressed) tint else restingFill)
    } else {
      alpha = if (isPressed) pressedAlpha * restingAlpha else restingAlpha
    }
    invalidate()
  }

  override fun onDraw(canvas: Canvas) {
    fill.setBounds(hitSlop, hitSlop, width - hitSlop, height - hitSlop)
    fill.draw(canvas)
    super.onDraw(canvas)
  }

  override fun getAccessibilityClassName(): CharSequence = Button::class.java.name

  override fun onInitializeAccessibilityNodeInfo(info: AccessibilityNodeInfo) {
    super.onInitializeAccessibilityNodeInfo(info)
    testId?.let { info.viewIdResourceName = it }
    info.isEnabled = isEnabled
  }

  @SuppressLint("ClickableViewAccessibility")
  override fun onTouchEvent(event: MotionEvent): Boolean = isEnabled && super.onTouchEvent(event)
}

/** A stroked 24-unit icon (MobileBotSvgIcon): 1.75 stroke, round caps and joins. */
class RosterIconView(context: Context) : View(context) {
  var paths: List<List<RosterPathOp>> = emptyList()
    set(value) { field = value; invalidate() }
  var color: Int = 0
    set(value) { field = value; invalidate() }
  private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    style = Paint.Style.STROKE
    strokeCap = Paint.Cap.ROUND
    strokeJoin = Paint.Join.ROUND
  }

  init {
    importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
  }

  override fun onDraw(canvas: Canvas) {
    super.onDraw(canvas)
    val unit = width / 24f
    val matrix = Matrix().apply { setScale(unit, unit) }
    paint.color = color
    paint.strokeWidth = 1.75f * unit
    for (ops in paths) {
      val path = ops.toAndroidPath()
      path.transform(matrix)
      canvas.drawPath(path, paint)
    }
  }
}
