package si.goat.mobile.features.media.studio

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.media.MediaCapabilitiesResponse
import si.goat.mobile.core.media.MediaLibraryFilter
import si.goat.mobile.core.media.MediaStudioMode

/**
 * User-visible text produced by Media logic, pickers, and controllers (pass-7 N8-307).
 * UI copy resolves from Android string resources (`strings_a8_media.xml`); [Raw] carries
 * host-returned text such as server errors or user prompts.
 */
sealed interface MediaText {
    data class Res(@StringRes val id: Int, val args: List<Any> = emptyList()) : MediaText {
        constructor(@StringRes id: Int, vararg args: Any) : this(id, args.toList())
    }

    data class Raw(val text: String) : MediaText
}

@Composable
fun MediaText.resolve(): String = when (this) {
    is MediaText.Res -> {
        if (args.isEmpty()) {
            stringResource(id)
        } else {
            val resolvedArgs = arrayOfNulls<Any>(args.size)
            for (i in args.indices) {
                resolvedArgs[i] = when (val arg = args[i]) {
                    is MediaText -> arg.resolve()
                    else -> arg
                }
            }
            @Suppress("UNCHECKED_CAST")
            stringResource(id, *(resolvedArgs as Array<Any>))
        }
    }
    is MediaText.Raw -> text
}

fun MediaText.resolve(resources: Resources): String = when (this) {
    is MediaText.Res -> {
        if (args.isEmpty()) {
            resources.getString(id)
        } else {
            val resolvedArgs = Array<Any>(args.size) { i ->
                when (val arg = args[i]) {
                    is MediaText -> arg.resolve(resources)
                    else -> arg
                }
            }
            resources.getString(id, *resolvedArgs)
        }
    }
    is MediaText.Raw -> text
}

@StringRes
fun MediaLibraryFilter.labelRes(): Int = when (this) {
    MediaLibraryFilter.ALL -> R.string.a8_media_filter_all
    MediaLibraryFilter.IMAGES -> R.string.a8_media_filter_images
    MediaLibraryFilter.VIDEOS -> R.string.a8_media_filter_videos
    MediaLibraryFilter.SAVED -> R.string.a8_media_filter_saved
}

@StringRes
fun MediaStudioMode.labelRes(): Int = when (this) {
    MediaStudioMode.IMAGE -> R.string.a8_media_mode_image
    MediaStudioMode.VIDEO -> R.string.a8_media_mode_video
    MediaStudioMode.EDIT -> R.string.a8_media_mode_edit
}

private val PROVIDER_DISPLAY_NAMES = mapOf(
    "openai" to "OpenAI",
    "google" to "Google Gemini",
    "xai" to "xAI",
    "codex_cli" to "Codex (ChatGPT)",
    "antigravity_cli" to "Antigravity (Gemini)",
    "grok_cli" to "Grok",
)
private val RAW_JSON_OR_STACK = Regex("""^\s*[\{\[]|\n\s*at\s+\S+|\bHTTP\s+\d{3}\b""", RegexOption.IGNORE_CASE)
private val RAW_CODE_TOKEN = Regex("""^[a-z][a-z0-9_.:-]{2,}$""")
private val RAW_ENV_SECRET = Regex("""\b[A-Z]{2,}_(?:API_KEY|KEY|TOKEN|SECRET)\b""")
private val HTTP_429_REGEX = Regex("""\b429\b""")
private val HTTP_401_403_REGEX = Regex("""\b(401|403)\b""")

fun formatMobileProviderName(provider: String?, capabilities: MediaCapabilitiesResponse? = null): String {
    val raw = provider?.trim().orEmpty()
    if (raw.isEmpty()) return ""
    capabilities?.providers?.firstOrNull { it.provider == raw }?.displayName?.takeIf { it.isNotBlank() }?.let { return it }
    return PROVIDER_DISPLAY_NAMES[raw.lowercase()] ?: raw
}

fun formatMobileModelDisplayName(
    provider: String?,
    modelId: String?,
    capabilities: MediaCapabilitiesResponse? = null,
): String {
    val rawModel = modelId?.trim().orEmpty()
    val rawProvider = provider?.trim().orEmpty()
    if (rawModel.isNotEmpty() && capabilities != null) {
        capabilities.models.firstOrNull {
            it.modelId == rawModel && (rawProvider.isEmpty() || it.provider == rawProvider)
        }?.displayName?.takeIf { it.isNotBlank() }?.let { return it }
        capabilities.models.firstOrNull { it.modelId == rawModel }?.displayName?.takeIf { it.isNotBlank() }?.let { return it }
    }
    return rawModel
}

fun formatMobileMediaModelLabel(
    provider: String?,
    modelId: String?,
    capabilities: MediaCapabilitiesResponse? = null,
): String {
    val providerName = formatMobileProviderName(provider, capabilities)
    val modelName = formatMobileModelDisplayName(provider, modelId, capabilities)
    if (providerName.isNotEmpty() && modelName.isNotEmpty() && modelName.contains(providerName, ignoreCase = true)) {
        return modelName
    }
    return when {
        providerName.isNotEmpty() && modelName.isNotEmpty() -> "$providerName \u00b7 $modelName"
        modelName.isNotEmpty() -> modelName
        else -> providerName
    }
}

@StringRes
fun formatMobileRatioDescriptorRes(ratio: String?): Int? = when (ratio?.trim()) {
    "1:1" -> R.string.a8_media_ratio_square
    "16:9" -> R.string.a8_media_ratio_widescreen
    "9:16" -> R.string.a8_media_ratio_vertical
    "4:3" -> R.string.a8_media_ratio_classic
    "3:4", "2:3", "4:5" -> R.string.a8_media_ratio_portrait
    "3:2", "5:4" -> R.string.a8_media_ratio_landscape
    "21:9" -> R.string.a8_media_ratio_cinema
    else -> null
}

fun sanitizeMobileMediaError(raw: String?, fallback: MediaText): MediaText {
    val text = raw?.trim().orEmpty()
    if (text.isEmpty()) return fallback
    val lower = text.lowercase()
    if (
        "rate_limit" in lower ||
        "rate limit" in lower ||
        "too many requests" in lower ||
        HTTP_429_REGEX.containsMatchIn(lower)
    ) {
        return MediaText.Res(R.string.a8_media_err_rate_limit)
    }
    if (
        RAW_ENV_SECRET.containsMatchIn(text) ||
        "unauthorized" in lower ||
        "invalid_api_key" in lower ||
        "invalid api key" in lower ||
        "authentication" in lower ||
        HTTP_401_403_REGEX.containsMatchIn(lower)
    ) {
        return MediaText.Res(R.string.a8_media_err_auth)
    }
    if (
        "econnrefused" in lower ||
        "failed to fetch" in lower ||
        "networkerror" in lower ||
        "enotfound" in lower ||
        "socket hang up" in lower
    ) {
        return MediaText.Res(R.string.a8_media_err_network)
    }
    if (
        "content_policy" in lower ||
        "safety" in lower ||
        "moderation" in lower ||
        "policy_violation" in lower
    ) {
        return MediaText.Res(R.string.a8_media_err_safety)
    }
    if ("timed out" in lower || "timeout" in lower || "etimedout" in lower) {
        return MediaText.Res(R.string.a8_media_err_timeout)
    }
    if (RAW_JSON_OR_STACK.containsMatchIn(text) || RAW_CODE_TOKEN.matches(text)) {
        return fallback
    }
    return MediaText.Raw(if (text.length > 220) "${text.take(217)}\u2026" else text)
}
