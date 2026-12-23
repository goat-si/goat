package ai.trygoat.bridge.security

import android.app.Activity
import android.os.Build
import android.view.WindowManager

/** The screens of this app grant access to the phone, so other apps may not cover them or see them in the app switcher. */
object WindowHardening {
    fun apply(activity: Activity) {
        activity.window.decorView.filterTouchesWhenObscured = true
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) activity.window.setHideOverlayWindows(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            activity.setRecentsScreenshotEnabled(false)
        } else {
            activity.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
    }
}

