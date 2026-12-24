package si.goat.mobile.features.settings.about

import java.net.URI
import java.util.Locale

/**
 * Legal document URL resolution and allow-list matching RN
 * `apps/mobile/src/features/settings/lib/legal-document-url.ts:1-60`.
 */
object LegalDocumentUrl {
    const val DEFAULT_MARKETING_SITE_URL = "https://trygoat.ai"

    val MARKETING_SITE_URL: URI = resolveMarketingSiteUrl(null)
    val PRIVACY_POLICY_URL: String = marketingSiteDocumentUrl("privacy-policy/")
    val SECURITY_POLICY_URL: String = marketingSiteDocumentUrl("security-policy/")
    val TERMS_OF_SERVICE_URL: String = marketingSiteDocumentUrl("terms-of-service/")
    val LEGAL_URL: String = marketingSiteDocumentUrl("legal/")

    /** How to delete an account, also for a person who has no computer paired. Opens in the browser. */
    val ACCOUNT_DELETION_URL: String = marketingSiteDocumentUrl("account/delete/")

    val ALLOWED_LEGAL_DOCUMENT_URLS: List<String> = listOf(
        LEGAL_URL,
        PRIVACY_POLICY_URL,
        TERMS_OF_SERVICE_URL,
        SECURITY_POLICY_URL,
    )

    private val ALLOWED_IDENTITIES: Set<String> =
        ALLOWED_LEGAL_DOCUMENT_URLS.mapNotNull(::webDocumentIdentity).toSet()

    fun resolveMarketingSiteUrl(override: String?): URI {
        val raw = override?.trim().takeUnless { it.isNullOrEmpty() } ?: DEFAULT_MARKETING_SITE_URL
        val parsed = runCatching { URI(raw) }.getOrNull()
        val base = if (parsed != null && isHttpScheme(parsed.scheme) && !parsed.authority.isNullOrEmpty()) {
            parsed
        } else {
            URI(DEFAULT_MARKETING_SITE_URL)
        }
        val cleanPath = (base.path ?: "").trimEnd('/') + "/"
        return URI(base.scheme.lowercase(Locale.ROOT), base.authority, cleanPath, null, null)
    }

    fun marketingSiteDocumentUrl(path: String, baseUrl: URI = MARKETING_SITE_URL): String =
        baseUrl.resolve(path).toString()

    fun webDocumentIdentity(value: String): String? {
        val parsed = runCatching { URI(value.trim()) }.getOrNull() ?: return null
        val scheme = parsed.scheme?.lowercase(Locale.ROOT) ?: return null
        if (!isHttpScheme(scheme)) return null
        val authority = parsed.authority?.lowercase(Locale.ROOT)?.takeIf { it.isNotEmpty() } ?: return null
        val pathname = (parsed.path ?: "").trimEnd('/').ifEmpty { "/" }
        return "$scheme://$authority$pathname"
    }

    fun isLegalDocumentUrl(value: String): Boolean {
        val identity = webDocumentIdentity(value) ?: return false
        return identity in ALLOWED_IDENTITIES
    }

    /** RN WebView originWhitelist: http, https, mailto (SettingsLegalDocumentRouteScreen.tsx:127). */
    fun isAllowedExternalScheme(value: String): Boolean {
        val scheme = runCatching { URI(value.trim()).scheme?.lowercase(Locale.ROOT) }.getOrNull() ?: return false
        return scheme == "http" || scheme == "https" || scheme == "mailto"
    }

    private fun isHttpScheme(scheme: String?): Boolean {
        val lower = scheme?.lowercase(Locale.ROOT) ?: return false
        return lower == "https" || lower == "http"
    }
}

/** Copy constants matching RN SettingsLegalRouteScreen.tsx:7 and SettingsLegalDocumentRouteScreen.tsx:46-165. */
object SettingsLegalCopy {
    const val DOCUMENT_NAME = "Legal"
    const val CLOSE_A11Y = "Close"
    const val OPEN_EXTERNAL_HEADER_A11Y = "Open legal documents in external browser"
    const val TRY_AGAIN = "Try again"
    const val OPEN_IN_BROWSER = "Open in browser"
    const val DEFAULT_LOAD_ERROR = "The page could not be loaded."

    fun errorTitle(documentName: String = DOCUMENT_NAME): String = "Couldn't load $documentName"

    fun httpErrorDetail(statusCode: Int): String = "The server returned status $statusCode."
}

/**
 * Pure state machine for the Legal WebView modal (RN SettingsLegalDocumentRouteScreen.tsx:36-165).
 */
data class SettingsLegalUiState(
    val documentName: String = SettingsLegalCopy.DOCUMENT_NAME,
    val documentUrl: String = LegalDocumentUrl.LEGAL_URL,
    val externalUrl: String = LegalDocumentUrl.LEGAL_URL,
    val reloadKey: Int = 0,
    val loadProgress: Float = 0f,
    val isInitialLoading: Boolean = true,
    val loadError: String? = null,
) {
    val safeExternalUrl: String
        get() = if (LegalDocumentUrl.isLegalDocumentUrl(externalUrl)) externalUrl else LegalDocumentUrl.LEGAL_URL

    val showProgressStrip: Boolean
        get() = loadError == null && loadProgress > 0f && loadProgress < 1f

    fun onLoadStart(): SettingsLegalUiState = copy(
        loadProgress = 0.05f,
        loadError = null,
    )

    fun onLoadProgress(progress: Float): SettingsLegalUiState {
        val clamped = progress.coerceIn(0f, 1f)
        return copy(
            loadProgress = clamped,
            isInitialLoading = if (clamped >= 1f) false else isInitialLoading,
        )
    }

    fun onLoadEnd(url: String?): SettingsLegalUiState {
        val nextExternal = if (url != null && LegalDocumentUrl.isLegalDocumentUrl(url)) url else externalUrl
        return copy(
            externalUrl = nextExternal,
            loadProgress = 0f,
            isInitialLoading = false,
        )
    }

    fun onError(description: String?): SettingsLegalUiState = copy(
        loadProgress = 0f,
        isInitialLoading = false,
        loadError = description?.takeIf { it.isNotBlank() } ?: SettingsLegalCopy.DEFAULT_LOAD_ERROR,
    )

    fun onHttpError(statusCode: Int, url: String?): SettingsLegalUiState {
        if (url == null || !LegalDocumentUrl.isLegalDocumentUrl(url)) return this
        if (statusCode < 400) return this
        return copy(
            loadProgress = 0f,
            isInitialLoading = false,
            loadError = SettingsLegalCopy.httpErrorDetail(statusCode),
        )
    }

    fun retry(): SettingsLegalUiState = copy(
        loadError = null,
        loadProgress = 0.05f,
        isInitialLoading = true,
        reloadKey = reloadKey + 1,
    )
}
