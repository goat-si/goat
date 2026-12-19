package si.goat.mobile.features.notifications

import androidx.compose.runtime.Immutable
import java.net.URI
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

enum class NotificationCategory(val label: String) {
    APPROVAL("Approval"),
    MENTION("Mention"),
    RUN_ALERT("Run Alert"),
    SYSTEM("System"),
}

@Immutable
sealed interface NotificationDeepLinkTarget {
    val canonicalRouteDescription: String

    @Immutable
    data class Thread(val threadId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "thread/$threadId"
    }

    @Immutable
    data class Approval(val decisionId: String, val threadId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "approval/$decisionId?thread=$threadId"
    }

    @Immutable
    data class PullRequest(val prId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "pr/$prId"
    }

    @Immutable
    data class Machine(val hostId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "machine/$hostId"
    }

    @Immutable
    data class FleetBot(val botId: String) : NotificationDeepLinkTarget {
        override val canonicalRouteDescription: String = "fleet/$botId"
    }
}

/**
 * Strict fail-closed deep-link parser mirroring iOS `NotificationDeepLinkResolver`.
 * Rejects arbitrary schemes, percent-encoded or literal traversal segments, userinfo/port/fragment
 * smuggling, multi-segment paths, extra/duplicate query params, and non-ASCII identifiers.
 */
object NotificationDeepLinkResolver {
    private val allowedSchemes = setOf("goat2", "goat2-native", "goat2-native-dev")

    fun resolve(rawUri: String): M4CResult<NotificationDeepLinkTarget> {
        val trimmed = rawUri.trim()
        if (trimmed.isEmpty() ||
            trimmed.contains('%') ||
            trimmed.contains('\\') ||
            trimmed.contains('#') ||
            !trimmed.all { it.code in 0x21..0x7E }
        ) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Blocked unsafe notification deep link: disallowed characters or encoding."),
            )
        }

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

        if (uri.rawUserInfo != null || uri.port != -1 || uri.rawFragment != null) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Blocked unsafe notification deep link: authority credentials, port, or fragment not allowed."),
            )
        }

        val host = uri.host?.lowercase().orEmpty()
        val rawPath = uri.rawPath.orEmpty()
        if (rawPath.contains("..")) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Blocked unsafe notification deep link: path traversal segment rejected."),
            )
        }
        val segments = rawPath.split('/').filter { it.isNotEmpty() }
        if (segments.size != 1) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Blocked unsafe notification deep link: expected exactly one path segment."),
            )
        }

        val primaryId = segments[0]
        if (!isValidIdentifier(primaryId)) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Notification deep link is missing a valid ASCII target identifier."),
            )
        }

        val rawQuery = uri.rawQuery
        return when (host) {
            "thread", "threads" -> {
                if (!rawQuery.isNullOrEmpty()) {
                    M4CResult.Failure(M4CServiceError.ValidationFailed("Unexpected query parameters on thread notification deep link."))
                } else {
                    M4CResult.Success(NotificationDeepLinkTarget.Thread(primaryId))
                }
            }
            "approval", "approvals" -> {
                val pairs = rawQuery?.split('&')?.filter { it.isNotEmpty() }.orEmpty()
                if (pairs.size != 1) {
                    return M4CResult.Failure(
                        M4CServiceError.ValidationFailed("Approval notification deep link requires exactly one valid thread query parameter."),
                    )
                }
                val pair = pairs[0]
                val eqIdx = pair.indexOf('=')
                val key = if (eqIdx > 0) pair.substring(0, eqIdx) else ""
                val threadId = if (eqIdx > 0) pair.substring(eqIdx + 1) else ""
                if (key != "thread" || !isValidIdentifier(threadId)) {
                    M4CResult.Failure(
                        M4CServiceError.ValidationFailed("Approval notification deep link requires exactly one valid thread query parameter."),
                    )
                } else {
                    M4CResult.Success(NotificationDeepLinkTarget.Approval(decisionId = primaryId, threadId = threadId))
                }
            }
            "pr", "pull-request" -> {
                if (!rawQuery.isNullOrEmpty()) {
                    M4CResult.Failure(M4CServiceError.ValidationFailed("Unexpected query parameters on PR notification deep link."))
                } else {
                    M4CResult.Success(NotificationDeepLinkTarget.PullRequest(primaryId))
                }
            }
            "machine", "machines" -> {
                if (!rawQuery.isNullOrEmpty()) {
                    M4CResult.Failure(M4CServiceError.ValidationFailed("Unexpected query parameters on machine notification deep link."))
                } else {
                    M4CResult.Success(NotificationDeepLinkTarget.Machine(primaryId))
                }
            }
            "fleet", "bot" -> {
                if (!rawQuery.isNullOrEmpty()) {
                    M4CResult.Failure(M4CServiceError.ValidationFailed("Unexpected query parameters on fleet notification deep link."))
                } else {
                    M4CResult.Success(NotificationDeepLinkTarget.FleetBot(primaryId))
                }
            }
            else -> M4CResult.Failure(
                M4CServiceError.ValidationFailed("Unsupported notification route target '$host'."),
            )
        }
    }

    private fun isValidIdentifier(value: String): Boolean {
        if (value.isEmpty() || value.length > 128) return false
        return value.all { ch ->
            (ch in '0'..'9') || (ch in 'A'..'Z') || (ch in 'a'..'z') || ch == '-' || ch == '_'
        }
    }
}

@Immutable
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

@Immutable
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

@Immutable
sealed interface NotificationsLoadState {
    data object Idle : NotificationsLoadState
    data object Loading : NotificationsLoadState
    @Immutable
    data class Loaded(val snapshot: NotificationsSnapshot) : NotificationsLoadState
    @Immutable
    data class Failed(val message: String) : NotificationsLoadState
}

@Immutable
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
