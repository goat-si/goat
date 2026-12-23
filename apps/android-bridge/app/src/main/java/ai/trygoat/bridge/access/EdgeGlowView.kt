package ai.trygoat.bridge.access

import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.os.Build
import android.view.Choreographer
import android.view.View
import androidx.annotation.RequiresApi
import ai.trygoat.bridge.R
import kotlin.math.PI
import kotlin.math.sin

/**
 * Draws the four glowing edges, the cursor and the touch ripple. It uses dark ink with a light line, so it can be seen on any
 * app. It takes no touches and stops drawing frames as soon as nothing moves.
 */
class EdgeGlowView(context: Context) : View(context), Choreographer.FrameCallback {
    private val density = resources.displayMetrics.density
    private val glowWidth = 28 * density
    private val dark = context.getColor(R.color.overlay_ink)
    private val light = context.getColor(R.color.overlay_line)
    private val edgePaint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val linePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.5f * density
        color = light
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = dark }
    private val shader: EdgeShader? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) runCatching { EdgeShader(dark, light) }.getOrNull() else null
    private var gradients: List<Pair<FloatArray, LinearGradient>> = emptyList()
    private var running = false
    private var lastFrameNanos = 0L
    private var seconds = 0f

    var glowing = false
        set(value) {
            if (field == value) return
            field = value
            update()
        }
    var cursor: Pair<Float, Float>? = null
        set(value) {
            field = value
            invalidate()
        }

    /** 0 to 1 while a touch is shown, null otherwise. */
    var ripple: Float? = null
        set(value) {
            field = value
            invalidate()
        }

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    }

    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        update()
    }

    override fun onDetachedFromWindow() {
        stop()
        super.onDetachedFromWindow()
    }

    override fun onSizeChanged(width: Int, height: Int, oldWidth: Int, oldHeight: Int) {
        val w = width.toFloat()
        val h = height.toFloat()
        fun gradient(x0: Float, y0: Float, x1: Float, y1: Float) =
            LinearGradient(x0, y0, x1, y1, dark, Color.TRANSPARENT, Shader.TileMode.CLAMP)
        gradients = listOf(
            floatArrayOf(0f, 0f, w, glowWidth) to gradient(0f, 0f, 0f, glowWidth),
            floatArrayOf(0f, h - glowWidth, w, h) to gradient(0f, h, 0f, h - glowWidth),
            floatArrayOf(0f, 0f, glowWidth, h) to gradient(0f, 0f, glowWidth, 0f),
            floatArrayOf(w - glowWidth, 0f, w, h) to gradient(w, 0f, w - glowWidth, 0f),
        )
    }

    private fun update() {
        // With animations turned off in Android the edges stay still.
        if (glowing && isShown && isAttachedToWindow && ValueAnimator.areAnimatorsEnabled()) start() else stop()
        invalidate()
    }

    private fun start() {
        if (running) return
        running = true
        lastFrameNanos = 0
        Choreographer.getInstance().postFrameCallback(this)
    }

    private fun stop() {
        running = false
        Choreographer.getInstance().removeFrameCallback(this)
    }

    override fun doFrame(frameTimeNanos: Long) {
        if (!running) return
        // At most 60 frames a second, also on a 120 Hz display.
        if (lastFrameNanos == 0L) lastFrameNanos = frameTimeNanos
        val elapsed = frameTimeNanos - lastFrameNanos
        if (elapsed >= MIN_FRAME_NANOS) {
            seconds += elapsed / 1_000_000_000f
            lastFrameNanos = frameTimeNanos
            invalidate()
        }
        Choreographer.getInstance().postFrameCallback(this)
    }

    override fun onDraw(canvas: Canvas) {
        if (glowing) drawEdges(canvas)
        cursor?.let { (x, y) -> drawCursor(canvas, x, y) }
    }

    private fun drawEdges(canvas: Canvas) {
        val strength = 0.85f + 0.15f * sin(seconds * PI.toFloat() * 0.8f)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && shader != null && canvas.isHardwareAccelerated) {
            edgePaint.shader = shader.at(width.toFloat(), height.toFloat(), glowWidth, seconds)
            edgePaint.alpha = 255
            // Only the edges are drawn, the middle of the screen costs nothing.
            val w = width.toFloat()
            val h = height.toFloat()
            canvas.drawRect(0f, 0f, w, glowWidth, edgePaint)
            canvas.drawRect(0f, h - glowWidth, w, h, edgePaint)
            canvas.drawRect(0f, glowWidth, glowWidth, h - glowWidth, edgePaint)
            canvas.drawRect(w - glowWidth, glowWidth, w, h - glowWidth, edgePaint)
            return
        }
        edgePaint.alpha = (strength * 150).toInt()
        for ((area, gradient) in gradients) {
            edgePaint.shader = gradient
            canvas.drawRect(area[0], area[1], area[2], area[3], edgePaint)
        }
        linePaint.alpha = (strength * 200).toInt()
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), linePaint)
    }

    private fun drawCursor(canvas: Canvas, x: Float, y: Float) {
        fillPaint.alpha = 220
        linePaint.alpha = 255
        canvas.drawCircle(x, y, 9 * density, fillPaint)
        canvas.drawCircle(x, y, 9 * density, linePaint)
        ripple?.let {
            linePaint.alpha = ((1 - it) * 255).toInt()
            canvas.drawCircle(x, y, (9 + 22 * it) * density, linePaint)
        }
    }

    private companion object {
        const val MIN_FRAME_NANOS = 15_500_000L
    }
}

@RequiresApi(Build.VERSION_CODES.TIRAMISU)
private class EdgeShader(dark: Int, light: Int) {
    private val shader = RuntimeShader(SOURCE).apply {
        setColorUniform("dark", dark)
        setColorUniform("light", light)
    }

    fun at(width: Float, height: Float, glowWidth: Float, seconds: Float): Shader = shader.apply {
        setFloatUniform("size", width, height)
        setFloatUniform("glow", glowWidth)
        setFloatUniform("seconds", seconds)
    }

    private companion object {
        const val SOURCE = """
            uniform float2 size;
            uniform float glow;
            uniform float seconds;
            layout(color) uniform half4 dark;
            layout(color) uniform half4 light;

            half4 main(float2 p) {
                float edge = min(min(p.x, size.x - p.x), min(p.y, size.y - p.y));
                float along = (p.x + p.y) / (size.x + size.y);
                float wave = 0.85 + 0.15 * sin(seconds * 2.5 + along * 12.566);
                float soft = 1.0 - smoothstep(0.0, glow, edge);
                float line = 1.0 - smoothstep(0.0, glow * 0.08, edge);
                float alpha = clamp(max(soft * soft * 0.62, line * 0.85) * wave, 0.0, 1.0);
                half3 tint = mix(dark.rgb, light.rgb, half(line));
                return half4(tint * half(alpha), half(alpha));
            }
        """
    }
}

