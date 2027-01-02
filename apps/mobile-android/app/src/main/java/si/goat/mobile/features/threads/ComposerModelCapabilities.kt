package si.goat.mobile.features.threads

import java.util.Locale
import kotlin.math.roundToLong
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.usage.ModelDescriptorsRecord
import si.goat.mobile.features.usage.ModelSwitchOptionsSanitizer

/** One selectable reasoning effort stop projected from a model's reasoning descriptor. */
data class ComposerModelEffortOption(
    val id: String,
    val label: String,
    val isDefault: Boolean = false,
)

/**
 * Normalized capability summary projected from a catalog model JSON object, matching
 * `goat2_client_core::thread_control::ModelCapabilitySummary` and `@goat2/client` 1:1.
 */
data class ComposerModelCapabilities(
    val contextLabel: String? = null,
    val maxOutputLabel: String? = null,
    val modalities: List<String> = emptyList(),
    val hasImage: Boolean = false,
    val hasVideo: Boolean = false,
    val hasAudio: Boolean = false,
    val hasPdf: Boolean = false,
    val hasReasoning: Boolean = false,
    val hasFast: Boolean = false,
    val hasWebSearch: Boolean = false,
    val hasMultiAgent: Boolean = false,
    val isRetiring: Boolean = false,
    val upgradeTargetSlug: String? = null,
    val effortOptions: List<ComposerModelEffortOption> = emptyList(),
    val defaultEffortId: String? = null,
    val hasExplicitOptionDescriptors: Boolean = false,
) {
    val hasVisibleMetadata: Boolean
        get() = contextLabel != null ||
            maxOutputLabel != null ||
            modalities.isNotEmpty() ||
            hasReasoning ||
            hasFast ||
            hasWebSearch ||
            hasMultiAgent ||
            isRetiring ||
            upgradeTargetSlug != null
}

/** Deterministic Kotlin projection matching `goat2_client_core::thread_control::summarize_model_capabilities_json`. */
internal object ComposerModelCapabilitiesResolver {
    private val fastServiceTierIds = setOf("fast", "ultrafast", "priority")
    private val fastSpeedTierIds = setOf("fast", "ultrafast")

    fun formatContextWindowTokens(tokens: Long?): String? {
        if (tokens == null || tokens <= 0L) return null
        if (tokens >= 1_000_000L) {
            if (tokens >= 1_048_576L && tokens % 1_048_576L == 0L) {
                return "${tokens / 1_048_576L}M"
            }
            if (tokens % 1_000_000L == 0L) {
                return "${tokens / 1_000_000L}M"
            }
            val formatted = String.format(Locale.US, "%.1f", tokens.toDouble() / 1_000_000.0)
            return "${formatted.removeSuffix(".0")}M"
        }
        if (tokens >= 1_000L) {
            val k = if (tokens % 1_000L != 0L && tokens % 1_024L == 0L) {
                tokens / 1_024L
            } else {
                (tokens.toDouble() / 1_000.0).roundToLong()
            }
            return "${k}K"
        }
        return tokens.toString()
    }

    fun summarize(
        rawModel: JSONObject,
        descriptorsRecord: ModelDescriptorsRecord? = null,
    ): ComposerModelCapabilities {
        val caps = rawModel.optJSONObject("capabilities") ?: rawModel
        val parsed = descriptorsRecord ?: ModelSwitchOptionsSanitizer.parseModelDescriptors(rawModel)
        val reasoning = parsed.reasoningDescriptor()
        val effortOptions = if (reasoning != null) {
            reasoning.selectableValues()
                .filterNot { wireVal ->
                    reasoning.id.equals("reasoningEffort", ignoreCase = true) &&
                        wireVal.equals("persistent", ignoreCase = true)
                }
                .map { wireVal ->
                    ComposerModelEffortOption(
                        id = wireVal,
                        label = reasoning.labelOf(wireVal),
                        isDefault = wireVal in reasoning.defaultChoiceIds,
                    )
                }
        } else {
            emptyList()
        }
        val defaultEffortId = if (effortOptions.isEmpty()) {
            null
        } else {
            reasoning?.defaultValue?.let { def ->
                effortOptions.firstOrNull { it.id.equals(def, ignoreCase = true) }?.id
            } ?: effortOptions.firstOrNull { it.isDefault }?.id
        }

        val inputModalities = caps.optJSONObject("inputModalities")
        val hasImage = inputModalities?.exactBool("image") == true
        val hasVideo = inputModalities?.exactBool("video") == true || (caps.has("videoInput") && !caps.isNull("videoInput"))
        val hasAudio = inputModalities?.exactBool("audio") == true || (caps.has("audioInput") && !caps.isNull("audioInput"))
        val hasPdf = inputModalities?.exactBool("pdf") == true
        val modalities = buildList {
            if (hasImage) add("image")
            if (hasVideo) add("video")
            if (hasAudio) add("audio")
            if (hasPdf) add("pdf")
        }

        val hasThinkingBool = parsed.descriptors.any { it.isBoolean && it.id.equals("thinking", ignoreCase = true) }
        val hasReasoning = caps.exactBool("supportsReasoning") == true ||
            rawModel.exactBool("supportsReasoningEffort") == true ||
            effortOptions.isNotEmpty() ||
            reasoning != null ||
            hasThinkingBool

        val hasFast = caps.exactBool("supportsFastMode") == true ||
            hasFastSpeedTiers(rawModel.optJSONArray("additionalSpeedTiers")) ||
            hasFastSpeedTiers(caps.optJSONArray("additionalSpeedTiers")) ||
            parsed.descriptors.any { d ->
                (d.isBoolean && d.id.equals("fastMode", ignoreCase = true)) ||
                    (!d.isBoolean &&
                        (d.id.equals("serviceTier", ignoreCase = true) || d.id.equals("speed", ignoreCase = true)) &&
                        d.allowedValues.any { it.trim().lowercase(Locale.US) in fastServiceTierIds }) ||
                    (!d.isBoolean &&
                        d.id.equals("additionalSpeedTiers", ignoreCase = true) &&
                        d.allowedValues.any { it.trim().lowercase(Locale.US) in fastSpeedTierIds })
            }

        val isRetiring = if (caps.has("retirementAt") && !caps.isNull("retirementAt")) {
            when (val raw = caps.opt("retirementAt")) {
                is String -> raw.trim().isNotEmpty()
                is Number -> raw.toLong() > 0L
                else -> false
            }
        } else {
            false
        }
        val upgradeTargetSlug = caps.optCleanString("upgradeTargetSlug")

        return ComposerModelCapabilities(
            contextLabel = formatContextWindowTokens(caps.optPositiveLong("contextWindowTokens")),
            maxOutputLabel = formatContextWindowTokens(caps.optPositiveLong("maxOutputTokens")),
            modalities = modalities,
            hasImage = hasImage,
            hasVideo = hasVideo,
            hasAudio = hasAudio,
            hasPdf = hasPdf,
            hasReasoning = hasReasoning,
            hasFast = hasFast,
            hasWebSearch = caps.exactBool("supportsWebSearch") == true,
            hasMultiAgent = caps.exactBool("supportsMultiAgent") == true,
            isRetiring = isRetiring,
            upgradeTargetSlug = upgradeTargetSlug,
            effortOptions = effortOptions,
            defaultEffortId = defaultEffortId,
            hasExplicitOptionDescriptors = parsed.hasExplicitDescriptors,
        )
    }

    private fun hasFastSpeedTiers(array: JSONArray?): Boolean {
        if (array == null) return false
        for (i in 0 until array.length()) {
            if (array.isNull(i)) continue
            val value = array.optString(i, "").trim().lowercase(Locale.US)
            if (value in fastSpeedTierIds) return true
        }
        return false
    }

    private fun JSONObject.exactBool(key: String): Boolean? =
        if (has(key) && !isNull(key)) opt(key) as? Boolean else null

    private fun JSONObject.optPositiveLong(key: String): Long? {
        if (!has(key) || isNull(key)) return null
        val raw = opt(key)
        if (raw is Boolean) return null
        val value = (raw as? Number)?.toDouble() ?: return null
        if (!value.isFinite() || value <= 0.0) return null
        val rounded = value.roundToLong()
        return rounded.takeIf { it > 0L }
    }

    private fun JSONObject.optCleanString(key: String): String? =
        if (!has(key) || isNull(key)) null else optString(key, "").trim().takeIf { it.isNotEmpty() }
}
