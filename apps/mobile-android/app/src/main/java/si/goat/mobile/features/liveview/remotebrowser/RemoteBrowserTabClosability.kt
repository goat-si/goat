package si.goat.mobile.features.liveview.remotebrowser

import java.net.URI
import java.util.Locale

/**
 * Explicit closability state for one browser tab from a paired phone (`PHIL-04` invariant silhouette).
 * 1:1 parity mirror of iOS `RemoteBrowserTabClosability.swift`.
 */
enum class RemoteBrowserTabClosability {
    CLOSABLE,
    BLOCKED_PERSONAL_PC_TAB,
    UNAVAILABLE;

    val isClosable: Boolean get() = this == CLOSABLE
    val isBlockedPersonalPcTab: Boolean get() = this == BLOCKED_PERSONAL_PC_TAB

    companion object {
        fun resolve(
            surface: RemoteBrowserSurface,
            phoneMayOperate: Boolean,
            hostAdvertisesControl: Boolean,
            liveAccess: RemoteBrowserLiveAccess,
            tabId: String?,
            tabs: List<RemoteBrowserTab>,
            ownersReady: Boolean,
            unavailableReason: String?,
        ): RemoteBrowserTabClosability {
            val trimmed = tabId?.trim().orEmpty()
            if (surface != RemoteBrowserSurface.BROWSER ||
                trimmed.isEmpty() ||
                !phoneMayOperate ||
                !hostAdvertisesControl ||
                liveAccess != RemoteBrowserLiveAccess.CONTROL ||
                unavailableReason == "windowGone" ||
                unavailableReason == "disconnected"
            ) {
                return UNAVAILABLE
            }
            val found = tabs.firstOrNull { it.tabId == trimmed }
            if (found != null) {
                return when (found.owner) {
                    RemoteBrowserTabOwner.AGENT -> CLOSABLE
                    RemoteBrowserTabOwner.PERSON -> BLOCKED_PERSONAL_PC_TAB
                    RemoteBrowserTabOwner.OTHER -> UNAVAILABLE
                }
            }
            return if (ownersReady) UNAVAILABLE else CLOSABLE
        }
    }
}

/** Formats a known web URL down to its safe host (and non-default port) for the View Mode page pill. */
object RemoteBrowserHostUrl {
    fun displayHost(rawUrl: String?): String? {
        val raw = rawUrl?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val uri = runCatching { URI(raw) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase(Locale.ROOT) ?: return null
        if (scheme != "http" && scheme != "https") return null
        val host = uri.host?.lowercase(Locale.ROOT)?.takeIf { it.isNotBlank() } ?: return null
        val defaultPort = if (scheme == "http") 80 else 443
        return if (uri.port != -1 && uri.port != defaultPort) "$host:${uri.port}" else host
    }

    fun safeExternalUrl(rawUrl: String?): String? {
        val raw = rawUrl?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        val uri = runCatching { URI(raw) }.getOrNull() ?: return null
        val scheme = uri.scheme?.lowercase(Locale.ROOT) ?: return null
        if ((scheme != "http" && scheme != "https") || uri.host.isNullOrBlank()) return null
        return raw
    }
}
