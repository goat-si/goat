package si.goat.mobile.features.notifications

import java.net.URI
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

enum class NotificationCategory(val label: String) {
    APPROVAL("Approval"),
    MENTION("Mention"),
    RUN_ALERT("Run Alert"),
    SYSTEM("System"),
}

sealed interface NotificationDeepLinkTarget {
    val canonicalRouteDescription: String

    data class Thread(val threadId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "thread/$threadId"
    }

    data class Approval(val decisionId: String, val threadId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "approval/$decisionId?thread=$threadId"
    }

    data class PullRequest(val prId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "pr/$prId"
    }

    data class Machine(val hostId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "machine/$hostId"
    }

    data class FleetBot(val botId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "fleet/$botId"
    }
}

/**
 * Strict fail-closed deep-link parser mirroring iOS `NotificationDeepLinkResolver`.
 * Uses `java.net.URI` so JVM unit tests execute deterministically without Android framework stubs.
 */
object NotificationDeepLinkResolver {
    private val allowedSchemes = setOf("goat2", "goat2-native", "goat2-native-dev")

    fun resolve(rawUri: String): M4CResult<NotificationDeepLinkTarget> {
        val trimmed = rawUri.trim()
        val uri = try {
            URI(trimmed)
        } catch (_: Exception) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Blocked unsafe notification deep link: malformed URI."),
            )
        }

        val scheme = uri.scheme?.lowercase()
        if (scheme == null || scheme !in allowedSchemes) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Blocked unsafe notification deep link: unsupported URI scheme."),
            )
        }

        val host = uri.host?.lowercase().orEmpty()
        val rawPath = uri.rawPath.orEmpty()
        val segments = rawPath.split('/').filter { it.isNotEmpty() }
        if (segments.any { it == ".." || it == "." }) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Blocked unsafe notification deep link: path traversal segment rejected."),
            )
        }

        val primaryId = segments.firstOrNull().orEmpty()
        if (!isValidIdentifier(primaryId)) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Notification deep link is missing a valid target identifier."),
            )
        }

        return when (host) {
            "thread", "threads" -> M4CResult.Success(NotificationDeepLinkTarget.Thread(primaryId))
            "approval", "approvals" -> {
                val threadId = extractQueryParam(uri.rawQuery, "thread").orEmpty()
                if (!isValidIdentifier(threadId)) {
                    M4CResult.Failure(
                        M4CServiceError.ValidationFailed("Approval notification deep link requires a valid thread identifier."),
                    )
                } else {
                    M4CResult.Success(NotificationDeepLinkTarget.Approval(decisionId = primaryId, threadId = threadId))
                }
            }
            "pr", "pull-request" -> M4CResult.Success(NotificationDeepLinkTarget.PullRequest(primaryId))
            "machine", "machines" -> M4CResult.Success(NotificationDeepLinkTarget.Machine(primaryId))
            "fleet", "bot" -> M4CResult.Success(NotificationDeepLinkTarget.FleetBot(primaryId))
            else -> M4CResult.Failure(
                M4CServiceError.ValidationFailed("Unsupported notification route target '$host'."),
            )
        }
    }

    private fun extractQueryParam(rawQuery: String?, key: String): String? {
        if (rawQuery.isNullOrEmpty()) return null
        return rawQuery.split('&').firstNotNullOfOrNull { pair ->
            val eqIdx = pair.indexOf('=')
            if (eqIdx <= 0) {
                null
            } else if (pair.substring(0, eqIdx) == key) {
                pair.substring(eqIdx + 1)
            } else {
                null
            }
        }
    }

    private fun isValidIdentifier(value: String): Boolean {
        if (value.isEmpty() || value.length > 128) return false
        return value.all { ch -> ch.isLetterOrDigit() || ch == '-' || ch == '_' }
    }
}

data class NotificationInboxItem(
    val id: String,
    val category: NotificationCategory,
    val title: String,
    val body: String,
    val sourceLabel: String,
    val machineName: String,
    val ageLabel: String,
    val isRead: Boolean,
    val isMuted: Boolean,
    val deepLinkUri: String,
    val requiresBiometricApproval: Boolean = false,
)

data class NotificationsSnapshot(
    val items: List<NotificationInboxItem>,
    val isOffline: Boolean = false,
) {
    val unreadCount: Int
        get() = items.count { !it.isRead && !it.isMuted }

    val mutedCount: Int
        get() = items.count { it.isMuted }
}

enum class NotificationsFilterOption(val label: String) {
    ALL("All"),
    UNREAD("Unread"),
    APPROVALS("Approvals"),
    MENTIONS("Mentions"),
    MUTED("Muted"),
}

sealed interface NotificationsLoadState {
    data object Idle : NotificationsLoadState
    data object Loading : NotificationsLoadState
    data class Loaded(val snapshot: NotificationsSnapshot) : NotificationsLoadState
    data class Failed(val message: String) : NotificationsLoadState
}

data class NotificationsUiState(
    val filter: NotificationsFilterOption = NotificationsFilterOption.ALL,
    val searchQuery: String = "",
    val loadState: NotificationsLoadState = NotificationsLoadState.Idle,
    val busyNotificationId: String? = null,
    val lastResolvedTarget: NotificationDeepLinkTarget? = null,
    val statusBannerMessage: String? = null,
    val actionErrorMessage: String? = null,
) {
    val snapshot: NotificationsSnapshot?
        get() = (loadState as? NotificationsLoadState.Loaded)?.snapshot

    val filteredItems: List<NotificationInboxItem>
        get() {
            val items = snapshot?.items ?: return emptyList()
            val query = searchQuery.trim().lowercase()
            return items.filter { item ->
                val matchesFilter = when (filter) {
                    NotificationsFilterOption.ALL -> !item.isMuted
                    NotificationsFilterOption.UNREAD -> !item.isRead && !item.isMuted
                    NotificationsFilterOption.APPROVALS -> item.category == NotificationCategory.APPROVAL && !item.isMuted
                    NotificationsFilterOption.MENTIONS -> item.category == NotificationCategory.MENTION && !item.isMuted
                    NotificationsFilterOption.MUTED -> item.isMuted
                }
                if (!matchesFilter) return@filter false
                if (query.isEmpty()) return@filter true
                item.title.lowercase().contains(query) ||
                    item.body.lowercase().contains(query) ||
                    item.sourceLabel.lowercase().contains(query) ||
                    item.machineName.lowercase().contains(query)
            }
        }
}
