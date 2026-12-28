package si.goat.mobile.features.threads

import java.util.Locale
import kotlin.math.roundToInt
import org.json.JSONArray

/** Connected upstream model source advertised by a multi-source provider runtime (e.g., Aside). */
data class ComposerProviderModelSource(
    val id: String,
    val label: String,
    val status: String? = null,
    val remainingPercent: Int? = null,
    val available: Boolean = true,
)

/** Combined active-source resolution and visible model filtering outcome for a provider tab. */
internal data class ProviderSourceResolution(
    val activeSource: ComposerProviderModelSource?,
    val visibleModels: List<ComposerModelOption>,
)

/**
 * Deterministic Kotlin mirror of `goat2_client_core::thread_control::provider_sources`
 * (and Web `ProviderSourceSwitcher.tsx` / `ModelPickerPanel.tsx:197-205`).
 */
internal object ComposerProviderSourceResolver {
    private const val MAX_SOURCES = 64

    fun parse(array: JSONArray?): List<ComposerProviderModelSource> {
        if (array == null || array.length() == 0) return emptyList()
        val out = ArrayList<ComposerProviderModelSource>(array.length().coerceAtMost(MAX_SOURCES))
        val seen = HashSet<String>()
        for (i in 0 until array.length()) {
            if (out.size >= MAX_SOURCES) break
            val obj = array.optJSONObject(i) ?: continue
            val id = obj.optCleanString("id") ?: continue
            val label = obj.optCleanString("label") ?: continue
            if (!seen.add(id.lowercase(Locale.US))) continue
            val status = obj.optCleanString("status")
            val remainingPercent = if (obj.has("remainingPercent") && !obj.isNull("remainingPercent")) {
                val raw = obj.optDouble("remainingPercent", Double.NaN)
                if (!raw.isNaN() && !raw.isInfinite()) raw.roundToInt().coerceIn(0, 100) else null
            } else {
                null
            }
            val available = if (obj.has("available") && !obj.isNull("available")) {
                obj.optBoolean("available", true)
            } else {
                true
            }
            out.add(
                ComposerProviderModelSource(
                    id = id,
                    label = label,
                    status = status,
                    remainingPercent = remainingPercent,
                    available = available,
                ),
            )
        }
        return out
    }

    fun brandDriver(source: ComposerProviderModelSource): String? {
        for (raw in listOf(source.id, source.label)) {
            val token = raw.trim().lowercase(Locale.US)
            if (token.isEmpty()) continue
            if (token == "aside" || token.startsWith("aside ") || token.startsWith("aside-")) return "aside"
            if (token == "anthropic" || token == "claude" || token == "claude-code" || "claude" in token) return "claudeAgent"
            if (token == "openai" || token == "openai-codex" || token == "opencodex" || token == "chatgpt" || token == "codex") return "codex"
            if (token == "google" || token == "gemini" || token == "antigravity" || "gemini" in token) return "antigravity"
            if (token == "grok" || token == "xai" || token == "x.ai") return "grok"
            if (token == "cursor") return "cursor"
            if (token == "opencode") return "opencode"
        }
        return null
    }

    fun matches(model: ComposerModelOption, source: ComposerProviderModelSource): Boolean {
        val sourceId = source.id.trim().lowercase(Locale.US)
        val sourceLabel = source.label.trim().lowercase(Locale.US)
        val sub = model.subProvider?.trim()?.lowercase(Locale.US)
        if (!sub.isNullOrEmpty() && ((sourceLabel.isNotEmpty() && sub == sourceLabel) || (sourceId.isNotEmpty() && sub == sourceId))) {
            return true
        }
        return sourceId.isNotEmpty() && model.id.trim().lowercase(Locale.US).startsWith("$sourceId/")
    }

    fun sourceForModel(
        model: ComposerModelOption,
        sources: List<ComposerProviderModelSource>,
    ): ComposerProviderModelSource? {
        if (sources.isEmpty()) return null
        return sources.firstOrNull { matches(model, it) }
    }

    fun resolveActiveSource(
        sources: List<ComposerProviderModelSource>,
        models: List<ComposerModelOption>,
        selectedModelId: String?,
        selectedSourceId: String?,
    ): ComposerProviderModelSource? {
        if (sources.isEmpty()) return null
        val hasAnyAvailable = sources.any { it.available }
        val explicitId = selectedSourceId?.trim()?.takeIf { it.isNotEmpty() }
        if (explicitId != null) {
            val explicit = sources.firstOrNull { it.id.trim() == explicitId }
            if (explicit != null && (explicit.available || !hasAnyAvailable)) return explicit
        }
        val selectedSlug = selectedModelId?.trim()?.takeIf { it.isNotEmpty() }
        if (selectedSlug != null) {
            val model = models.firstOrNull { it.id.trim() == selectedSlug }
            if (model != null) {
                val matched = sources.firstOrNull { matches(model, it) }
                if (matched != null && (matched.available || !hasAnyAvailable)) return matched
            }
            val slugLower = selectedSlug.lowercase(Locale.US)
            val byPrefix = sources.firstOrNull { source ->
                val id = source.id.trim().lowercase(Locale.US)
                id.isNotEmpty() && slugLower.startsWith("$id/")
            }
            if (byPrefix != null && (byPrefix.available || !hasAnyAvailable)) return byPrefix
        }
        return sources.firstOrNull { it.available } ?: sources.firstOrNull()
    }

    fun resolveAndFilter(
        sources: List<ComposerProviderModelSource>,
        models: List<ComposerModelOption>,
        selectedModelId: String?,
        selectedSourceId: String?,
    ): ProviderSourceResolution {
        if (sources.isEmpty()) return ProviderSourceResolution(null, models)
        val active = resolveActiveSource(sources, models, selectedModelId, selectedSourceId)
            ?: return ProviderSourceResolution(null, models)
        val filtered = models.filter { matches(it, active) }
        val hasSourceMetadata = models.any { model ->
            !model.subProvider.isNullOrBlank() || sources.any { matches(model, it) }
        }
        val visible = if (filtered.isNotEmpty() || !active.available || hasSourceMetadata) filtered else models
        return ProviderSourceResolution(active, visible)
    }

    private fun org.json.JSONObject.optCleanString(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key, "").trim().takeIf { it.isNotEmpty() }
}
