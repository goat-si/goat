package si.goat.mobile.designsystem.components

import android.view.ViewGroup
import android.webkit.WebView

/**
 * Removes a page whose renderer the system has ended. All pages of the app share one renderer process, and Android ends
 * the app unless each page's `WebViewClient.onRenderProcessGone` lets its view go like this and returns true.
 * The view takes no other call afterwards.
 */
internal fun WebView.leaveAfterRendererLoss() {
    (parent as? ViewGroup)?.removeView(this)
    destroy()
}
