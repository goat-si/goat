package si.goat.mobile.testsupport

import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import android.view.WindowManager
import androidx.lifecycle.ProcessLifecycleOwner
import org.robolectric.RuntimeEnvironment
import si.goat.mobile.app.GoatNativeApplication

internal fun captureAllWindows(activity: Activity): Bitmap {
    val decor = activity.window.decorView
    val width = decor.width
    val height = decor.height
    val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(bitmap)
    rootViews().filter { it.isAttachedToWindow && it.width > 0 && it.height > 0 }.forEach { view ->
        val params = view.layoutParams as? WindowManager.LayoutParams
        if (view !== decor && params != null && (params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND) != 0) {
            canvas.drawColor(android.graphics.Color.argb((params.dimAmount * 255).toInt(), 0, 0, 0))
        }
        val dx = if (view.width < width) (width - view.width) / 2f else 0f
        val dy = if (view.height < height) (height - view.height) / 2f else 0f
        canvas.save()
        canvas.translate(dx, dy)
        view.draw(canvas)
        canvas.restore()
    }
    return bitmap
}

@Suppress("UNCHECKED_CAST")
internal fun rootViews(): List<View> {
    val global = Class.forName("android.view.WindowManagerGlobal")
    val instance = global.getMethod("getInstance").invoke(null)
    val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
    return views.toList()
}

/** The app in front. Saved computers are dialed only then, so take it before building a client that needs a socket. */
internal fun foregroundApplication(): GoatNativeApplication =
    (RuntimeEnvironment.getApplication() as GoatNativeApplication).apply {
        lifecycleDriver.onStart(ProcessLifecycleOwner.get())
        check(lifecycleDriver.awaitIdleForTests(10_000L)) { "The lifecycle callbacks did not finish" }
    }
