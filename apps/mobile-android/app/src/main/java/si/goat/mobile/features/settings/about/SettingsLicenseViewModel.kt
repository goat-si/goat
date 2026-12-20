package si.goat.mobile.features.settings.about

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.net.URI
import java.net.URLDecoder
import java.net.URLEncoder
import java.util.Locale

/**
 * One open-source license notice entry (RN packages/goat2-client/src/shared/thirdPartyLicenses.ts:3-11,
 * SettingsOpenSourceLicensesRouteScreen.tsx:69-274).
 */
data class SettingsLicenseEntry(
    val entryKey: String,
    val name: String,
    val version: String? = null,
    val license: String,
    val bundles: List<String> = listOf("android"),
    val noticeText: String,
    val sourceUrl: String? = null,
    val kind: String = "package",
) {
    /** Subtitle shown on list rows (RN SettingsOpenSourceLicensesRouteScreen.tsx:77). */
    val rowDescription: String
        get() = listOfNotNull(
            version?.takeIf { it.isNotBlank() },
            license.takeIf { it.isNotBlank() },
        ).joinToString(" \u00B7 ")

    /** Validated HTTP/HTTPS project source link, or null (RN SettingsOpenSourceLicensesRouteScreen.tsx:216). */
    val safeSourceUrl: String?
        get() {
            val raw = sourceUrl?.trim().takeUnless { it.isNullOrEmpty() } ?: return null
            val scheme = runCatching { URI(raw).scheme?.lowercase(Locale.ROOT) }.getOrNull()
            return if (scheme == "http" || scheme == "https") raw else null
        }

    /** Metadata line on detail screen (RN SettingsOpenSourceLicensesRouteScreen.tsx:243-245). */
    val detailSubtitle: String
        get() = listOfNotNull(
            version?.takeIf { it.isNotBlank() },
            license.takeIf { it.isNotBlank() },
            SettingsLicenseCatalog.formatBundles(bundles).takeIf { it.isNotBlank() },
        ).joinToString(" \u00B7 ")
}

/** Copy constants matching RN SettingsOpenSourceLicensesRouteScreen.tsx:110-263. */
object SettingsLicenseCopy {
    const val LIST_TITLE = "Open source licenses"
    const val SEARCH_PLACEHOLDER = "Search packages"
    const val SEARCH_A11Y = "Search open-source licenses"
    const val CLEAR_SEARCH_A11Y = "Clear package search"
    const val NO_MATCH = "No licenses match that search."
    const val BUILD_UNAVAILABLE = "License notices are unavailable in this build."
    const val DETAIL_TITLE = "License notice"
    const val NOTICE_UNAVAILABLE = "This license notice is unavailable."
    const val PROJECT_SOURCE = "Project source"
    const val PROJECT_SOURCE_HINT = "Opens the project website"
}

/**
 * Pure filtering, bundle localization and entry-key helpers matching
 * RN thirdPartyLicenses.ts:82-129 and SettingsOpenSourceLicensesRouteScreen.tsx:32-57.
 */
object SettingsLicenseCatalog {
    private val WHITESPACE = Regex("\\s+")

    fun entryKey(kind: String, name: String, version: String?): String {
        val versionJson = if (version == null) "null" else "\"${escapeJson(version)}\""
        val raw = "[\"${escapeJson(kind)}\",\"${escapeJson(name)}\",$versionJson]"
        return URLEncoder.encode(raw, Charsets.UTF_8.name()).replace("+", "%20")
    }

    fun localizedBundle(bundle: String): String = when (bundle) {
        "android" -> "Android"
        "assets" -> "Assets"
        "desktop" -> "Desktop"
        "device-tools" -> "Device tools"
        "ios" -> "iOS"
        "mobile" -> "Mobile"
        "server" -> "Server"
        "web" -> "Web"
        else -> bundle
    }

    fun formatBundles(bundles: List<String>): String =
        bundles.map(::localizedBundle).joinToString(", ")

    /** RN thirdPartyLicenses.ts:82-99: whitespace-split terms must all appear in name/version/license/bundles. */
    fun filter(entries: List<SettingsLicenseEntry>, query: String): List<SettingsLicenseEntry> {
        val terms = query.trim().lowercase(Locale.ROOT).split(WHITESPACE).filter { it.isNotEmpty() }
        if (terms.isEmpty()) return entries
        return entries.filter { entry ->
            val searchable = buildList {
                add(entry.name)
                entry.version?.let(::add)
                add(entry.license)
                addAll(entry.bundles)
                entry.bundles.forEach { add(localizedBundle(it)) }
            }.joinToString(" ").lowercase(Locale.ROOT)
            terms.all { term -> searchable.contains(term) }
        }
    }

    fun findEntry(entries: List<SettingsLicenseEntry>, entryKey: String): SettingsLicenseEntry? {
        val decodedTarget = decodeKey(entryKey)
        return entries.firstOrNull { candidate ->
            candidate.entryKey == entryKey || decodeKey(candidate.entryKey) == decodedTarget
        }
    }

    private fun decodeKey(raw: String): String =
        runCatching { URLDecoder.decode(raw.replace("+", "%2B"), Charsets.UTF_8.name()) }.getOrDefault(raw)

    private fun escapeJson(value: String): String =
        value.replace("\\", "\\\\").replace("\"", "\\\"")
}

sealed interface SettingsLicensesLoadState {
    data object Loading : SettingsLicensesLoadState
    data object Unavailable : SettingsLicensesLoadState
    data class Loaded(val entries: List<SettingsLicenseEntry>) : SettingsLicensesLoadState
}

data class SettingsLicensesUiState(
    val loadState: SettingsLicensesLoadState = SettingsLicensesLoadState.Loading,
    val query: String = "",
) {
    val entries: List<SettingsLicenseEntry>
        get() = (loadState as? SettingsLicensesLoadState.Loaded)?.entries.orEmpty()

    val filteredEntries: List<SettingsLicenseEntry>
        get() = SettingsLicenseCatalog.filter(entries, query)

    fun entryFor(entryKey: String): SettingsLicenseEntry? =
        SettingsLicenseCatalog.findEntry(entries, entryKey)
}

/**
 * Loads third-party license notices from a local [SettingsLicenseManifestSource] and manages
 * flat package search state (RN SettingsOpenSourceLicensesRouteScreen.tsx:84-274).
 */
class SettingsLicensesViewModel(
    private val manifestSource: SettingsLicenseManifestSource? = null,
    private val loadDispatcher: CoroutineDispatcher? = null,
) : ViewModel() {
    private val state = MutableStateFlow(SettingsLicensesUiState())
    val uiState: StateFlow<SettingsLicensesUiState> = state.asStateFlow()
    private var loadGeneration = 0

    fun load() {
        val source = manifestSource
        if (source == null) {
            ++loadGeneration
            state.update { it.copy(loadState = SettingsLicensesLoadState.Unavailable) }
            return
        }
        val generation = ++loadGeneration
        state.update { it.copy(loadState = SettingsLicensesLoadState.Loading) }
        viewModelScope.launch {
            val entries = try {
                if (loadDispatcher != null) {
                    withContext(loadDispatcher) { source.load() }
                } else {
                    source.load()
                }
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                null
            }
            if (generation != loadGeneration) return@launch
            val next = if (entries == null) {
                SettingsLicensesLoadState.Unavailable
            } else {
                SettingsLicensesLoadState.Loaded(entries)
            }
            state.update { it.copy(loadState = next) }
        }
    }

    fun setQuery(query: String) {
        state.update { it.copy(query = query) }
    }
}
