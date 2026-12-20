package si.goat.mobile.features.devtools.mcpapp

import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.core.media.McpAppHostDisplayMode
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/** RN `McpAppDisplayMode` supported on mobile (`McpAppWebView.tsx:464`). */
internal enum class McpAppDisplayMode(val wireValue: String) {
    INLINE("inline"),
    FULLSCREEN("fullscreen"),
    ;

    fun toHostDisplayMode(): McpAppHostDisplayMode = when (this) {
        INLINE -> McpAppHostDisplayMode.INLINE
        FULLSCREEN -> McpAppHostDisplayMode.FULLSCREEN
    }
}

internal data class McpAppFullscreenResolution(
    val conversationThreadId: String,
    val result: HostCallResult<McpAppDocument>,
)

/**
 * Resolves the conversation thread (`McpAppFullscreenScreen.tsx:26-59,132-136`) and stored tool item
 * with its revision (`McpAppFullscreenScreen.tsx:137-146`).
 */
internal suspend fun resolveMcpAppForFullscreen(
    host: GoatRichContentHost,
    route: GoatRoute.ThreadMcpApp,
): McpAppFullscreenResolution {
    val conversationThreadId = host.conversationThreadFor(
        environmentId = route.ref.environmentId,
        threadId = route.ref.threadId,
        requested = route.conversationThreadId,
    )
    val result = host.resolveMcpApp(
        environmentId = route.ref.environmentId,
        threadId = route.ref.threadId,
        itemId = route.itemId,
        revision = route.revision,
    )
    return McpAppFullscreenResolution(
        conversationThreadId = conversationThreadId,
        result = result,
    )
}

/**
 * Coordinates fullscreen exit requests and awaiting-user auto-exit (`McpAppFullscreenScreen.tsx:117-162`).
 * Waits for focus before popping when covered by another screen, and auto-exits when the conversation
 * thread awaits user approval or input while fullscreen is on top.
 */
internal class McpAppFullscreenExitCoordinator(
    private val isTopRoute: () -> Boolean,
    private val onGoBack: () -> Unit,
) {
    var didExit: Boolean = false
        private set
    var exitPending: Boolean = false
        private set

    fun requestExit() {
        if (!didExit) {
            if (isTopRoute()) {
                didExit = true
                onGoBack()
            } else {
                exitPending = true
            }
        }
    }

    fun onTopRouteChanged(nowTop: Boolean) {
        if (exitPending && nowTop && !didExit) {
            didExit = true
            onGoBack()
        }
    }

    fun onAwaitingUserChanged(awaitingUser: Boolean, nowTop: Boolean = isTopRoute()) {
        if (awaitingUser && nowTop && !exitPending && !didExit) {
            didExit = true
            onGoBack()
        }
    }

    suspend fun observeAutoExit(
        host: GoatRichContentHost,
        environmentId: String,
        conversationThreadId: String,
        topRouteFlow: StateFlow<Boolean>,
    ) {
        combine(
            host.observeAwaitingUser(environmentId, conversationThreadId),
            topRouteFlow,
        ) { awaiting, nowTop -> awaiting to nowTop }.collect { (awaiting, nowTop) ->
            onTopRouteChanged(nowTop)
            onAwaitingUserChanged(awaiting, nowTop)
        }
    }
}

/**
 * Coordinates inline -> fullscreen navigation and returning inline when fullscreen closes
 * (`McpAppWebView.tsx:249,305-318,565-596`).
 */
internal class McpAppInlinePresentationController(
    private val environmentId: String,
    private val threadId: String,
    private val conversationThreadId: String,
    private val itemId: String,
    private val revisionProvider: () -> String?,
    private val navigator: GoatNavigator,
    private val hostEntryKey: Long?,
) {
    var presentedFullscreen: Boolean = false
        private set

    val isHostFocused: Boolean
        get() = if (hostEntryKey != null) {
            navigator.stack.lastOrNull()?.key == hostEntryKey
        } else {
            navigator.stack.isEmpty()
        }

    fun buildFullscreenRoute(): GoatRoute.ThreadMcpApp = GoatRoute.ThreadMcpApp(
        ref = GoatThreadRef(environmentId, threadId),
        itemId = itemId,
        conversationThreadId = conversationThreadId,
        revision = revisionProvider(),
    )

    fun tryEnterFullscreen(
        awaitingUser: Boolean,
        userActivated: Boolean,
        onBeforeNavigate: (() -> Unit)? = null,
    ): Boolean {
        if (!userActivated || awaitingUser || !isHostFocused) return false
        val target = buildFullscreenRoute()
        if (!navigator.canDraw(target)) return false
        onBeforeNavigate?.invoke()
        if (!navigator.navigate(target)) return false
        presentedFullscreen = true
        return true
    }

    fun checkReturnedFromFullscreen(): Boolean {
        if (presentedFullscreen && isHostFocused) {
            presentedFullscreen = false
            return true
        }
        return false
    }
}

/**
 * Handles UI-surface MCP Apps JSON-RPC 2.0 messages relayed from the sandboxed frame before
 * forwarding host-side tool/resource/link/message requests to [si.goat.mobile.core.media.McpAppSession]
 * (`packages/client-runtime/src/mcpApps/host.ts:220-360`, `McpAppWebView.tsx:564-656`).
 */
internal class McpAppProtocolHandler(
    private val displayMode: McpAppDisplayMode,
    private val postToApp: (String) -> Unit,
    private val isAwaitingUser: () -> Boolean,
    private val isFocused: () -> Boolean,
    private val onInlineHeightChanged: ((Int) -> Unit)? = null,
    private val onEnterFullscreen: (() -> Boolean)? = null,
    private val onExitFullscreen: (() -> Unit)? = null,
    private val onRequestTeardown: (() -> Unit)? = null,
    private val forwardToSession: (messageJson: String, userActivated: Boolean) -> Unit,
) {
    private var declaredDisplayModes: Set<String>? = null

    fun handleFrameMessage(messageJson: String, userActivated: Boolean) {
        val message = parseJsonObject(messageJson)
        if (message == null || message.opt("jsonrpc") != "2.0") {
            forwardToSession(messageJson, userActivated)
            return
        }
        val method = message.opt("method") as? String
        if (method == null) {
            forwardToSession(messageJson, userActivated)
            return
        }
        val params = message.opt("params") as? JSONObject ?: JSONObject()
        val id = message.opt("id")
        val hasId = isValidJsonRpcId(id)

        when {
            hasId && method == "ui/initialize" -> {
                captureDeclaredDisplayModes(params)
                forwardToSession(messageJson, userActivated)
            }
            hasId && method == "ui/request-display-mode" -> {
                handleRequestDisplayMode(id!!, params, userActivated)
            }
            !hasId && method == "ui/notifications/size-changed" -> {
                if (displayMode == McpAppDisplayMode.INLINE) {
                    val rawHeight = (params.opt("height") as? Number)?.toDouble()
                    val clamped = mcpAppInlineHeight(rawHeight)
                    if (clamped != null) {
                        onInlineHeightChanged?.invoke(clamped)
                    }
                }
                forwardToSession(messageJson, userActivated)
            }
            !hasId && method == "ui/notifications/request-teardown" -> {
                onRequestTeardown?.invoke()
            }
            else -> {
                forwardToSession(messageJson, userActivated)
            }
        }
    }

    private fun captureDeclaredDisplayModes(params: JSONObject) {
        val capabilities = params.opt("appCapabilities") as? JSONObject ?: return
        val declared = capabilities.opt("availableDisplayModes") as? JSONArray ?: return
        val modes = LinkedHashSet<String>()
        for (index in 0 until declared.length()) {
            val item = declared.opt(index)
            if (item is String) {
                modes += item
            }
        }
        declaredDisplayModes = modes
    }

    private fun handleRequestDisplayMode(id: Any, params: JSONObject, userActivated: Boolean) {
        val requested = params.opt("mode") as? String
        val appModes = declaredDisplayModes
        val allowed = requested != null &&
            requested in HOST_DISPLAY_MODES &&
            (appModes == null || requested in appModes)

        if (!allowed || requested == displayMode.wireValue) {
            respondDisplayMode(id, displayMode.wireValue)
            return
        }

        if (requested == McpAppDisplayMode.FULLSCREEN.wireValue && displayMode == McpAppDisplayMode.INLINE) {
            if (!userActivated || isAwaitingUser() || !isFocused()) {
                respondDisplayMode(id, McpAppDisplayMode.INLINE.wireValue)
                return
            }
            val entered = onEnterFullscreen?.invoke() == true
            if (!entered) {
                respondDisplayMode(id, McpAppDisplayMode.INLINE.wireValue)
            }
            return
        }

        if (requested == McpAppDisplayMode.INLINE.wireValue && displayMode == McpAppDisplayMode.FULLSCREEN) {
            respondDisplayMode(id, McpAppDisplayMode.INLINE.wireValue)
            onExitFullscreen?.invoke()
            return
        }

        respondDisplayMode(id, displayMode.wireValue)
    }

    private fun respondDisplayMode(id: Any, mode: String) {
        val response = JSONObject().apply {
            put("jsonrpc", "2.0")
            put("id", id)
            put("result", JSONObject().put("mode", mode))
        }
        postToApp(response.toString())
    }

    private companion object {
        val HOST_DISPLAY_MODES: Set<String> = setOf(
            McpAppDisplayMode.INLINE.wireValue,
            McpAppDisplayMode.FULLSCREEN.wireValue,
        )

        fun parseJsonObject(raw: String): JSONObject? {
            if (raw.isBlank()) return null
            return try {
                val tokener = JSONTokener(raw)
                val value = tokener.nextValue()
                if (tokener.nextClean() != '\u0000') return null
                value as? JSONObject
            } catch (_: Exception) {
                null
            }
        }

        fun isValidJsonRpcId(value: Any?): Boolean = when (value) {
            is String -> true
            is Int, is Long -> true
            is Double -> value.isFinite()
            is Float -> value.isFinite()
            else -> false
        }
    }
}
