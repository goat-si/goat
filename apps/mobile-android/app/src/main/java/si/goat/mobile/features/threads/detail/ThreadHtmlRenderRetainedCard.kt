package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.artifacts.SavableVisualKind
import si.goat.mobile.features.artifacts.SavableVisualCard
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.livehtml.HTML_RENDER_MAX_FRAGMENT_BYTES
import si.goat.mobile.features.richcontent.livehtml.LIVE_VISUAL_DEFAULT_HEIGHT
import si.goat.mobile.features.richcontent.livehtml.LIVE_VISUAL_MIN_HEIGHT
import si.goat.mobile.features.richcontent.livehtml.LiveVisualCard
import si.goat.mobile.features.richcontent.livehtml.extractHtmlRenderVisualFragment
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle

private const val HTML_RENDER_MIN_HEIGHT_DP = 80
private const val HTML_RENDER_MAX_HEIGHT_DP = 2_000
private const val HTML_RENDER_CACHE_MAX_ENTRIES = 48
private const val MAX_ENVELOPE_DEPTH = 5
private val HTML_RENDER_PLACEHOLDER_SHAPE = RoundedCornerShape(14.dp)

data class ThreadHtmlRenderReference(
    val attachmentId: String,
    val title: String,
    val heightDp: Int? = null,
)

internal data class ThreadHtmlRenderCandidate(
    val itemId: String,
    val runId: String?,
    val reference: ThreadHtmlRenderReference?,
    val fallbackTitle: String,
    val allowProbedNoRender: Boolean,
)

sealed interface ThreadHtmlRenderResolution {
    data class Ready(
        val attachmentId: String,
        val title: String,
        val htmlFragment: String,
        val initialHeightDp: Int?,
    ) : ThreadHtmlRenderResolution

    data object NotApplicable : ThreadHtmlRenderResolution

    data class Unavailable(
        val reason: String?,
        val isConfirmedRender: Boolean = true,
    ) : ThreadHtmlRenderResolution
}

private sealed interface RpcReferenceLookup {
    data class Found(val reference: ThreadHtmlRenderReference) : RpcReferenceLookup
    data object NotPresent : RpcReferenceLookup
    data object RpcFailure : RpcReferenceLookup
}

/**
 * Detects completed `html.render` tool items from [ThreadFeedActivity] or `get_turn_item` JSON,
 * mirroring RN `packages/shared/src/toolOutput.ts:htmlRenderFromToolItem`,
 * `packages/shared/src/goatMcpToolPresentationBase.ts:parseGoatMcpToolName`, and iOS
 * `LiveGoatCoreClientFeedProjection+CompletedItems.swift:228-242`.
 */
object ThreadHtmlRenderDetector {
    private val DIRECT_CANONICAL_NAMES = setOf(
        "html.render",
        "html_render",
        "goat_html_render",
    )

    private val WRAPPER_CANONICAL_NAMES = setOf(
        "goat_call",
        "execute",
    )

    private val GOAT_SERVER_ALIASES = setOf(
        "goat",
        "goat-direct",
        "goat_direct",
        "goatdirect",
        "t3-code",
        "t3_code",
        "t3code",
    )

    private val MCP_DOUBLE_UNDERSCORE_REGEX = Regex("""^mcp__(.+?)__(.+)$""")
    private val NAMESPACE_REGEX = Regex("""^(goat[-_]direct|goatdirect|goat|t3-code|t3_code|t3code)(?:[.:/]|\s*·\s*)(.+)$""")
    private val PREFIXED_REGEX = Regex("""^(?:mcp[-_]{1,2})?(?:goat[-_]direct|goatdirect|goat|t3[-_ ]?code)(?:__|[-_.:/ ])(.+)$""")
    private val OPENCODE_THREAD_SERVER_REGEX = Regex("""^(?:goat|t3-code)-""")

    /** Mirrors `parseGoatMcpToolName` across Claude, Codex, Antigravity/Gemini, and OpenCode tool names. */
    internal fun canonicalToolName(rawName: String?): String? {
        val label = rawName?.trim()?.lowercase(Locale.US)?.takeIf { it.isNotEmpty() } ?: return null
        if (label in DIRECT_CANONICAL_NAMES || label in WRAPPER_CANONICAL_NAMES) return label

        MCP_DOUBLE_UNDERSCORE_REGEX.matchEntire(label)?.let { m ->
            val server = m.groupValues[1]
            val tool = m.groupValues[2]
            return if (server in GOAT_SERVER_ALIASES) tool else null
        }

        NAMESPACE_REGEX.matchEntire(label)?.let { m ->
            return m.groupValues[2]
        }

        PREFIXED_REGEX.matchEntire(label)?.let { m ->
            val candidate = m.groupValues[1]
            if (candidate in DIRECT_CANONICAL_NAMES || candidate in WRAPPER_CANONICAL_NAMES) {
                return candidate
            }
        }

        if (OPENCODE_THREAD_SERVER_REGEX.containsMatchIn(label)) {
            val allKnown = DIRECT_CANONICAL_NAMES + WRAPPER_CANONICAL_NAMES
            var longest: String? = null
            for (known in allKnown) {
                if (label.endsWith("_$known") && known.length > (longest?.length ?: 0)) {
                    longest = known
                }
            }
            if (longest != null) return longest
        }
        return null
    }

    fun isDirectHtmlRenderToolName(rawName: String?): Boolean =
        canonicalToolName(rawName) in DIRECT_CANONICAL_NAMES

    fun isWrapperToolName(rawName: String?): Boolean =
        canonicalToolName(rawName) in WRAPPER_CANONICAL_NAMES

    fun extractReferenceFromOutput(rawOutput: String?): ThreadHtmlRenderReference? {
        val text = rawOutput?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        if (!text.contains("htmlRender")) return null
        val parsed = runCatching {
            when {
                text.startsWith("{") -> JSONObject(text)
                text.startsWith("[") -> JSONArray(text)
                else -> {
                    val brace = text.indexOf('{')
                    if (brace >= 0) JSONObject(text.substring(brace)) else null
                }
            }
        }.getOrNull() ?: return null
        return extractFromAny(parsed, depth = 0)
    }

    /**
     * Parses a `get_turn_item` JSON payload into a verified [ThreadHtmlRenderReference].
     * Host-verified `outputMeta.htmlRender` is always trusted; scanning raw `output`/`result`
     * requires the turn item's `toolName` (and `input.path` / `surface.call` args for `goat_call`)
     * to actually target `html.render` (or OpenCode `execute`) so unrelated tool outputs cannot
     * spoof an interactive HTML card.
     */
    fun extractReferenceFromJson(root: JSONObject): ThreadHtmlRenderReference? {
        val turnItem = root.optJSONObject("turnItem")
            ?: root.optJSONObject("value")?.optJSONObject("turnItem")
            ?: root.optJSONObject("item")
            ?: root
        val body = turnItem.optJSONObject("body") ?: turnItem

        // 1. Host-verified outputMeta.htmlRender (already capability-validated by the host).
        val outputMeta = body.optJSONObject("outputMeta") ?: turnItem.optJSONObject("outputMeta")
        outputMeta?.optJSONObject("htmlRender")?.let(::parseReferenceObject)?.let { return it }

        // 2. Raw output scan: verify tool capability first (RN htmlRenderFromToolItem parity).
        val rawToolName = body.optNonNullString("toolName")
            .ifBlank { turnItem.optNonNullString("toolName") }
            .ifBlank { body.optNonNullString("name") }
            .ifBlank { turnItem.optNonNullString("name") }
        val inputObj = body.optJSONObject("input")
            ?: turnItem.optJSONObject("input")
            ?: body.optJSONObject("arguments")
            ?: turnItem.optJSONObject("arguments")
        if (rawToolName.isNotBlank() && !isVerifiedHtmlRenderTurnItem(rawToolName, inputObj)) {
            return null
        }

        val rawOutput = body.opt("output") ?: turnItem.opt("output") ?: body.opt("result") ?: turnItem.opt("result")
        return if (rawOutput != null && rawOutput !== JSONObject.NULL) {
            extractFromAny(rawOutput, depth = 0)
        } else {
            null
        }
    }

    internal fun isVerifiedHtmlRenderTurnItem(toolName: String, input: JSONObject?): Boolean {
        val canonical = canonicalToolName(toolName)
        if (canonical in DIRECT_CANONICAL_NAMES) return true
        if (canonical == "execute") return true
        if (canonical != "goat_call") return false
        if (input == null) return false
        val path = input.optNonNullString("path").trim().ifEmpty { input.optNonNullString("tool").trim() }
        if (isDirectHtmlRenderToolName(path)) return true
        if (path.equals("surface.call", ignoreCase = true)) {
            val args = input.optJSONObject("args") ?: return false
            val resource = args.optNonNullString("resource").trim()
            val verb = args.optNonNullString("verb").trim()
            return resource.equals("html", ignoreCase = true) && verb.equals("render", ignoreCase = true)
        }
        return false
    }

    internal fun detect(activity: ThreadFeedActivity): ThreadHtmlRenderCandidate? {
        if (activity.kind != ThreadFeedItemKind.DYNAMIC_TOOL) return null
        if (activity.lifecycle != ThreadFeedLifecycle.COMPLETED || activity.indicatesFailure) return null
        val itemId = activity.id.removeSuffix(":tool").trim()
        if (itemId.isEmpty()) return null

        val inlineRef = extractReferenceFromOutput(activity.detail)
        val directTool = isDirectHtmlRenderToolName(activity.callText) || isDirectHtmlRenderToolName(activity.label)
        val wrapperTool = isWrapperToolName(activity.callText) || isWrapperToolName(activity.label)

        if (inlineRef != null) {
            if (!directTool && !wrapperTool && !activity.callText.isNullOrBlank()) {
                return null
            }
            return ThreadHtmlRenderCandidate(
                itemId = itemId,
                runId = activity.runId,
                reference = inlineRef,
                fallbackTitle = inlineRef.title.ifBlank { activity.label },
                allowProbedNoRender = wrapperTool && !directTool,
            )
        }
        if (directTool) {
            val fallback = activity.detail?.trim()?.takeIf { it.isNotEmpty() && !it.startsWith("{") && !it.startsWith("[") }
                ?: activity.label.trim().takeIf { it.isNotEmpty() && !isDirectHtmlRenderToolName(it) }
                ?: ""
            return ThreadHtmlRenderCandidate(
                itemId = itemId,
                runId = activity.runId,
                reference = null,
                fallbackTitle = fallback,
                allowProbedNoRender = false,
            )
        }
        val detailText = activity.detail?.trim().orEmpty()
        if (wrapperTool && detailText.isNotEmpty()) {
            val looksLikeTruncatedHtmlRenderJson =
                (detailText.startsWith("{") || detailText.startsWith("[")) &&
                    detailText.contains("htmlRender")
            val looksLikeOutputMetaTitle =
                !detailText.startsWith("{") &&
                    !detailText.startsWith("[") &&
                    !detailText.startsWith("Notification settle:", ignoreCase = true)
            if (looksLikeTruncatedHtmlRenderJson || looksLikeOutputMetaTitle) {
                val fallback = if (looksLikeOutputMetaTitle) detailText.take(120) else ""
                return ThreadHtmlRenderCandidate(
                    itemId = itemId,
                    runId = activity.runId,
                    reference = null,
                    fallbackTitle = fallback,
                    allowProbedNoRender = true,
                )
            }
        }
        return null
    }

    private fun extractFromAny(value: Any?, depth: Int): ThreadHtmlRenderReference? {
        if (value == null || value === JSONObject.NULL || depth > MAX_ENVELOPE_DEPTH) return null
        return when (value) {
            is String -> {
                val trimmed = value.trim()
                if (!trimmed.contains("htmlRender")) return null
                val nested = runCatching {
                    when {
                        trimmed.startsWith("{") -> JSONObject(trimmed)
                        trimmed.startsWith("[") -> JSONArray(trimmed)
                        else -> null
                    }
                }.getOrNull() ?: return null
                extractFromAny(nested, depth + 1)
            }
            is JSONArray -> {
                for (i in 0 until minOf(value.length(), 32)) {
                    extractFromAny(value.opt(i), depth + 1)?.let { return it }
                }
                null
            }
            is JSONObject -> {
                if (value.optBoolean("isError", false) ||
                    value.optBoolean("is_error", false) ||
                    value.optString("status", "").equals("error", ignoreCase = true) ||
                    (value.has("error") && !value.isNull("error"))
                ) {
                    return null
                }
                value.optJSONObject("htmlRender")?.let(::parseReferenceObject)?.let { return it }
                value.optJSONObject("outputMeta")?.optJSONObject("htmlRender")?.let(::parseReferenceObject)?.let { return it }
                for (key in arrayOf("turnItem", "item", "body", "value", "structuredContent", "result", "output", "content", "text")) {
                    if (value.has(key) && !value.isNull(key)) {
                        extractFromAny(value.opt(key), depth + 1)?.let { return it }
                    }
                }
                null
            }
            else -> null
        }
    }

    private fun parseReferenceObject(obj: JSONObject): ThreadHtmlRenderReference? {
        val attachmentId = obj.optNonNullString("attachmentId").trim()
        if (attachmentId.isEmpty()) return null
        val title = obj.optNonNullString("title").trim()
        val rawHeight = if (obj.has("height") && !obj.isNull("height")) obj.optDouble("height", Double.NaN) else Double.NaN
        val heightDp = if (rawHeight.isFinite() && rawHeight > 0.0) {
            kotlin.math.ceil(rawHeight).toInt().coerceIn(HTML_RENDER_MIN_HEIGHT_DP, HTML_RENDER_MAX_HEIGHT_DP)
        } else {
            null
        }
        return ThreadHtmlRenderReference(
            attachmentId = attachmentId,
            title = title,
            heightDp = heightDp,
        )
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}

/**
 * Bounded in-memory LRU cache for resolved `html.render` retained cards so `LazyColumn` scroll
 * recycling mounts `LiveVisualCard` immediately with zero reload flash or redundant RPCs.
 * Keyed by `(hostTag, environmentId, threadId, runId, itemId)` so switching hosts or reusing ACP
 * item IDs across runs never collides or serves stale entries.
 */
object ThreadHtmlRenderCache {
    private val lock = Any()
    private val entries = object : LinkedHashMap<String, ThreadHtmlRenderResolution>(32, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ThreadHtmlRenderResolution>?): Boolean =
            size > HTML_RENDER_CACHE_MAX_ENTRIES
    }

    fun hostScopeTag(host: GoatRichContentHost): String =
        "${host::class.java.name}@${System.identityHashCode(host)}"

    fun cacheKey(
        hostTag: String,
        environmentId: String,
        threadId: String,
        runId: String?,
        itemId: String,
    ): String = "${hostTag.trim()}::${environmentId.trim()}::${threadId.trim()}::${runId.orEmpty().trim()}::${itemId.trim()}"

    fun get(key: String): ThreadHtmlRenderResolution? = synchronized(lock) { entries[key] }

    fun put(key: String, value: ThreadHtmlRenderResolution) {
        if (value is ThreadHtmlRenderResolution.Unavailable) return
        synchronized(lock) { entries[key] = value }
    }

    fun clearForTests() {
        synchronized(lock) { entries.clear() }
    }
}

/**
 * Resolves an `html.render` retained tool item (via inline reference or `get_turn_item` RPC) and
 * downloads its authenticated HTML blob through [GoatRichContentHost.loadThreadAttachment],
 * supporting both local hosts and remote relay machines.
 */
object ThreadHtmlRenderAttachmentResolver {
    suspend fun resolve(
        host: GoatRichContentHost,
        environmentId: String,
        threadId: String,
        itemId: String,
        runId: String?,
        inlineReference: ThreadHtmlRenderReference?,
        fallbackTitle: String,
        allowProbedNoRender: Boolean,
        forceRefresh: Boolean = false,
    ): ThreadHtmlRenderResolution {
        val key = ThreadHtmlRenderCache.cacheKey(
            hostTag = ThreadHtmlRenderCache.hostScopeTag(host),
            environmentId = environmentId,
            threadId = threadId,
            runId = runId,
            itemId = itemId,
        )
        if (!forceRefresh) {
            ThreadHtmlRenderCache.get(key)?.let { return it }
        }

        val reference = if (inlineReference != null && !allowProbedNoRender) {
            inlineReference
        } else {
            when (
                val lookup = resolveReferenceViaRpc(
                    host = host,
                    environmentId = environmentId,
                    threadId = threadId,
                    itemId = itemId,
                    runId = runId,
                )
            ) {
                is RpcReferenceLookup.Found -> lookup.reference
                RpcReferenceLookup.NotPresent -> {
                    return if (allowProbedNoRender) {
                        ThreadHtmlRenderResolution.NotApplicable.also { ThreadHtmlRenderCache.put(key, it) }
                    } else {
                        ThreadHtmlRenderResolution.Unavailable(null)
                    }
                }
                RpcReferenceLookup.RpcFailure -> {
                    // Never poison the cache on transient offline/timeout/RPC failure.
                    return ThreadHtmlRenderResolution.Unavailable(
                        reason = null,
                        isConfirmedRender = !allowProbedNoRender,
                    )
                }
            }
        }

        val fetched = withContext(Dispatchers.IO) {
            host.loadThreadAttachment(
                environmentId = environmentId,
                threadId = threadId,
                attachmentId = reference.attachmentId,
            )
        }
        return when (fetched) {
            is HostCallResult.Failure -> ThreadHtmlRenderResolution.Unavailable(fetched.error.displayMessage)
            is HostCallResult.Success -> {
                val rawHtml = fetched.value.bytes.toString(Charsets.UTF_8)
                val fragment = extractHtmlRenderVisualFragment(rawHtml)
                if (fragment.isBlank()) {
                    ThreadHtmlRenderResolution.Unavailable(null)
                } else {
                    ThreadHtmlRenderResolution.Ready(
                        attachmentId = reference.attachmentId,
                        title = reference.title.ifBlank { fallbackTitle },
                        htmlFragment = fragment,
                        initialHeightDp = reference.heightDp,
                    ).also { ThreadHtmlRenderCache.put(key, it) }
                }
            }
        }
    }

    private suspend fun resolveReferenceViaRpc(
        host: GoatRichContentHost,
        environmentId: String,
        threadId: String,
        itemId: String,
        runId: String?,
    ): RpcReferenceLookup {
        val controlOps = host as? ThreadControlOperationsClient ?: return RpcReferenceLookup.RpcFailure
        val scopedThreadKey = HostScopedThreadId.format(environmentId, threadId)
        val res = withContext(Dispatchers.IO) {
            controlOps.getTurnItem(scopedThreadKey, itemId, runId)
        }
        return when (res) {
            is CoreValueResult.Success -> {
                val parsed = ThreadHtmlRenderDetector.extractReferenceFromJson(res.value)
                if (parsed != null) RpcReferenceLookup.Found(parsed) else RpcReferenceLookup.NotPresent
            }
            is CoreValueResult.Failure -> RpcReferenceLookup.RpcFailure
        }
    }
}

/**
 * Retained `html.render` tool-result card mounted in Android Thread Detail, matching RN
 * `ThreadHtmlRender` (`HtmlRenderWebView.tsx`) and iOS `ThreadFeedRetainedItemView.swift`.
 */
@Composable
internal fun ThreadHtmlRenderRetainedCard(
    row: ThreadFeedRow.HtmlRender,
    modifier: Modifier = Modifier,
) {
    val scope = LocalRichContentScope.current ?: return
    val threadId = scope.threadId?.takeIf { it.isNotBlank() } ?: return
    val environmentId = scope.environmentId
    val hostTag = remember(scope.host) { ThreadHtmlRenderCache.hostScopeTag(scope.host) }
    val cacheKey = remember(hostTag, environmentId, threadId, row.runId, row.itemId) {
        ThreadHtmlRenderCache.cacheKey(hostTag, environmentId, threadId, row.runId, row.itemId)
    }
    val defaultTitle = stringResource(R.string.rich_live_visual_default_title)
    val effectiveFallbackTitle = row.fallbackTitle.ifBlank { defaultTitle }

    var retryNonce by remember(cacheKey) { mutableIntStateOf(0) }
    var resolution by remember(cacheKey) {
        mutableStateOf<ThreadHtmlRenderResolution?>(ThreadHtmlRenderCache.get(cacheKey))
    }

    LaunchedEffect(cacheKey, retryNonce) {
        if (retryNonce == 0 && resolution != null) return@LaunchedEffect
        resolution = ThreadHtmlRenderAttachmentResolver.resolve(
            host = scope.host,
            environmentId = environmentId,
            threadId = threadId,
            itemId = row.itemId,
            runId = row.runId,
            inlineReference = row.reference,
            fallbackTitle = effectiveFallbackTitle,
            allowProbedNoRender = row.allowProbedNoRender,
            forceRefresh = retryNonce > 0,
        )
    }

    when (val state = resolution) {
        is ThreadHtmlRenderResolution.Ready -> {
            SavableVisualCard(
                kind = SavableVisualKind.HTML,
                source = state.htmlFragment,
                title = state.title.ifBlank { effectiveFallbackTitle },
                isFinal = true,
                modifier = modifier,
            ) {
                LiveVisualCard(
                    id = "html-render:${row.runId.orEmpty()}:${row.itemId}:${state.attachmentId}",
                    html = state.htmlFragment,
                    isFinal = true,
                    title = state.title.ifBlank { effectiveFallbackTitle },
                    initialHeightDp = state.initialHeightDp,
                    maxBytes = HTML_RENDER_MAX_FRAGMENT_BYTES,
                    onRequestFix = scope.onRequestVisualFix,
                )
            }
        }

        ThreadHtmlRenderResolution.NotApplicable -> Unit

        is ThreadHtmlRenderResolution.Unavailable -> {
            if (!state.isConfirmedRender) return
            val colors = GoatTheme.colors
            val heightDp = (row.reference?.heightDp ?: LIVE_VISUAL_DEFAULT_HEIGHT)
                .coerceAtLeast(LIVE_VISUAL_MIN_HEIGHT)
            val reloadA11y = stringResource(R.string.action_retry_named_a11y, effectiveFallbackTitle)
            val unavailableText = state.reason?.takeIf { it.isNotBlank() }
                ?: stringResource(R.string.media_attachment_unavailable)
            Box(
                modifier = modifier
                    .fillMaxWidth()
                    .padding(vertical = 8.dp)
                    .height(heightDp.dp)
                    .clip(HTML_RENDER_PLACEHOLDER_SHAPE)
                    .background(colors.card, HTML_RENDER_PLACEHOLDER_SHAPE)
                    .border(GoatTokens.BorderWidth, colors.border, HTML_RENDER_PLACEHOLDER_SHAPE)
                    .semantics {
                        role = Role.Button
                        contentDescription = reloadA11y
                    }
                    .clickable {
                        resolution = null
                        retryNonce += 1
                    },
                contentAlignment = Alignment.Center,
            ) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = unavailableText,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = stringResource(R.string.action_retry),
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundTertiary,
                    )
                }
            }
        }

        null -> {
            if (!row.allowProbedNoRender) {
                val colors = GoatTheme.colors
                val heightDp = (row.reference?.heightDp ?: LIVE_VISUAL_DEFAULT_HEIGHT)
                    .coerceAtLeast(LIVE_VISUAL_MIN_HEIGHT)
                Box(
                    modifier = modifier
                        .fillMaxWidth()
                        .padding(vertical = 8.dp)
                        .height(heightDp.dp)
                        .clip(HTML_RENDER_PLACEHOLDER_SHAPE)
                        .background(colors.card, HTML_RENDER_PLACEHOLDER_SHAPE)
                        .border(GoatTokens.BorderWidth, colors.border, HTML_RENDER_PLACEHOLDER_SHAPE),
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(22.dp),
                        strokeWidth = 2.dp,
                        color = colors.foregroundMuted,
                    )
                }
            }
        }
    }
}
