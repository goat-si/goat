package si.goat.mobile.features.voice.live

import android.annotation.SuppressLint
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.webkit.JavascriptInterface
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import org.json.JSONObject

/** One WebRTC connection with its microphone. It makes one offer, and a reconnect opens a new one. */
internal interface LiveVoiceWebRtcPeer {
    val events: Flow<LiveMediaEvent>

    /** May be called from any thread. */
    fun send(command: LiveMediaCommand)

    /** Stops the microphone and the sound at once and removes the page. */
    fun close()
}

internal fun interface LiveVoiceWebRtcPeerFactory {
    /** [readsProvider] asks for the messages of the OpenAI data channel. */
    fun open(readsProvider: Boolean): LiveVoiceWebRtcPeer
}

/** The media page in use. [LiveVoiceMediaStage] keeps it in the window, so Android does not treat it as hidden. */
internal object LiveVoiceMediaViews {
    @SuppressLint("StaticFieldLeak") // It is built with the application context and leaves with its call.
    private val _current = MutableStateFlow<View?>(null)
    val current: StateFlow<View?> = _current.asStateFlow()

    fun show(view: View) {
        _current.value = view
    }

    fun hide(view: View) {
        _current.compareAndSet(view, null)
    }
}

/** Holds the invisible media page of a running call. TalkBack and touches never reach it. */
@Composable
internal fun LiveVoiceMediaStage() {
    val page by LiveVoiceMediaViews.current.collectAsStateWithLifecycle()
    page?.let { view ->
        key(view) {
            AndroidView(
                factory = {
                    (view.parent as? ViewGroup)?.removeView(view)
                    view
                },
                modifier = Modifier.size(1.dp).clearAndSetSemantics { },
            )
        }
    }
}

/** Only the media page itself may capture, and only sound. Everything else a page can ask for is refused. */
internal fun answerLiveMediaPermission(request: PermissionRequest) {
    val origin = request.origin
    val isPage = origin?.scheme == "https" && "${origin.scheme}://${origin.authority}" == LIVE_MEDIA_ORIGIN
    if (isPage && request.resources.orEmpty().toList() == listOf(PermissionRequest.RESOURCE_AUDIO_CAPTURE)) {
        request.grant(arrayOf(PermissionRequest.RESOURCE_AUDIO_CAPTURE))
    } else {
        request.deny()
    }
}

/**
 * WebRTC without a native library: the phone's own WebView runs an isolated page with no network address, no storage and no
 * way to navigate (RN `LiveRtcMedia.tsx`).
 */
internal class WebViewLiveVoicePeer(context: Context, readsProvider: Boolean) : LiveVoiceWebRtcPeer {
    private val main = Handler(Looper.getMainLooper())
    private val incoming = Channel<LiveMediaEvent>(Channel.UNLIMITED)
    override val events: Flow<LiveMediaEvent> = incoming.receiveAsFlow()

    /** Used on the main thread only. */
    private var page: WebView? = null
    private var closed = false

    init {
        onMain { open(context.applicationContext, readsProvider) }
    }

    @SuppressLint("SetJavaScriptEnabled", "AddJavascriptInterface")
    private fun open(context: Context, readsProvider: Boolean) {
        if (closed) return
        // A phone can have no WebView, or one that is being updated right now.
        val view = runCatching { WebView(context) }.getOrNull()
        if (view == null) {
            incoming.trySend(LiveMediaEvent.Unsupported)
            return
        }
        page = view
        view.alpha = 0f
        view.isFocusable = false
        view.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        view.settings.apply {
            javaScriptEnabled = true
            mediaPlaybackRequiresUserGesture = false
            allowFileAccess = false
            allowContentAccess = false
            domStorageEnabled = false
            cacheMode = WebSettings.LOAD_NO_CACHE
            setGeolocationEnabled(false)
            setSupportMultipleWindows(false)
        }
        view.webChromeClient = object : WebChromeClient() {
            override fun onPermissionRequest(request: PermissionRequest) = answerLiveMediaPermission(request)
        }
        view.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean = true

            /** Without this answer Android ends the whole app together with the page's process. */
            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                incoming.trySend(LiveMediaEvent.Failed())
                removePage(rendererIsGone = true)
                return true
            }
        }
        view.addJavascriptInterface(Bridge(), LIVE_MEDIA_BRIDGE)
        LiveVoiceMediaViews.show(view)
        view.loadDataWithBaseURL(LIVE_MEDIA_URL, liveMediaHtml(readsProvider), "text/html", "utf-8", null)
    }

    private inner class Bridge {
        /** WebView calls this on a thread of its own. */
        @JavascriptInterface
        fun postMessage(raw: String?) {
            incoming.trySend(decodeLiveMediaEvent(raw) ?: LiveMediaEvent.Failed())
        }
    }

    override fun send(command: LiveMediaCommand) = onMain { page?.run(command) }

    private fun WebView.run(command: LiveMediaCommand) =
        evaluateJavascript("goatLiveCommand(${JSONObject.quote(command.encode())})", null)

    override fun close() = onMain {
        closed = true
        page?.run(LiveMediaCommand(stop = true))
        removePage(rendererIsGone = false)
        incoming.close()
    }

    private fun removePage(rendererIsGone: Boolean) {
        val view = page ?: return
        page = null
        LiveVoiceMediaViews.hide(view)
        if (!rendererIsGone) {
            view.removeJavascriptInterface(LIVE_MEDIA_BRIDGE)
            view.stopLoading()
        }
        (view.parent as? ViewGroup)?.removeView(view)
        view.destroy()
    }

    private fun onMain(work: () -> Unit) {
        if (Looper.myLooper() == main.looper) work() else main.post(work)
    }
}
