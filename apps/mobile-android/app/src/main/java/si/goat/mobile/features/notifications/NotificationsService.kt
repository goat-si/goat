package si.goat.mobile.features.notifications

import si.goat.mobile.features.settings.M4CCutoverGateProvider
import si.goat.mobile.features.settings.M4CCutoverGateStatus
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

interface NotificationsService {
    suspend fun loadNotifications(): M4CResult<NotificationsSnapshot>
    suspend fun setNotificationRead(id: String, isRead: Boolean): M4CResult<NotificationsSnapshot>
    suspend fun markAllRead(): M4CResult<NotificationsSnapshot>
    suspend fun setNotificationMuted(id: String, isMuted: Boolean): M4CResult<NotificationsSnapshot>
}

class UnconfiguredNotificationsService : NotificationsService {
    override suspend fun loadNotifications(): M4CResult<NotificationsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadNotifications"))

    override suspend fun setNotificationRead(id: String, isRead: Boolean): M4CResult<NotificationsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setNotificationRead($id, $isRead)"))

    override suspend fun markAllRead(): M4CResult<NotificationsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("markAllRead"))

    override suspend fun setNotificationMuted(id: String, isMuted: Boolean): M4CResult<NotificationsSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setNotificationMuted($id, $isMuted)"))
}

class CutoverGatedNotificationsService(
    private val underlying: NotificationsService,
    private val cutoverGate: M4CCutoverGateProvider,
) : NotificationsService {
    private suspend inline fun <T> guarded(
        operation: String,
        block: () -> M4CResult<T>,
    ): M4CResult<T> = when (val gate = cutoverGate.evaluate(operation)) {
        M4CCutoverGateStatus.Allowed -> block()
        is M4CCutoverGateStatus.Blocked -> M4CResult.Failure(M4CServiceError.CutoverBlocked(gate.reason))
    }

    override suspend fun loadNotifications(): M4CResult<NotificationsSnapshot> =
        guarded("loading notifications") { underlying.loadNotifications() }

    override suspend fun setNotificationRead(id: String, isRead: Boolean): M4CResult<NotificationsSnapshot> =
        guarded("updating notification read state") { underlying.setNotificationRead(id, isRead) }

    override suspend fun markAllRead(): M4CResult<NotificationsSnapshot> =
        guarded("marking all notifications read") { underlying.markAllRead() }

    override suspend fun setNotificationMuted(id: String, isMuted: Boolean): M4CResult<NotificationsSnapshot> =
        guarded("updating notification mute state") { underlying.setNotificationMuted(id, isMuted) }
}

class PreviewNotificationsService(
    initialSnapshot: NotificationsSnapshot = defaultSnapshot(),
) : NotificationsService {
    private val lock = Any()
    private var snapshot: NotificationsSnapshot = initialSnapshot

    @Volatile
    var forcedError: M4CServiceError? = null

    private inline fun mutate(
        transform: (NotificationsSnapshot) -> M4CResult<NotificationsSnapshot>,
    ): M4CResult<NotificationsSnapshot> {
        forcedError?.let { return M4CResult.Failure(it) }
        return synchronized(lock) {
            val res = transform(snapshot)
            if (res is M4CResult.Success) {
                snapshot = res.value
            }
            res
        }
    }

    override suspend fun loadNotifications(): M4CResult<NotificationsSnapshot> = mutate { M4CResult.Success(it) }

    override suspend fun setNotificationRead(id: String, isRead: Boolean): M4CResult<NotificationsSnapshot> =
        mutate { current ->
            if (current.items.none { it.id == id }) {
                return@mutate M4CResult.Failure(M4CServiceError.NotFound("Notification $id"))
            }
            val updated = current.items.map { if (it.id == id) it.copy(isRead = isRead) else it }
            M4CResult.Success(current.copy(items = updated))
        }

    override suspend fun markAllRead(): M4CResult<NotificationsSnapshot> = mutate { current ->
        M4CResult.Success(current.copy(items = current.items.map { it.copy(isRead = true) }))
    }

    override suspend fun setNotificationMuted(id: String, isMuted: Boolean): M4CResult<NotificationsSnapshot> =
        mutate { current ->
            if (current.items.none { it.id == id }) {
                return@mutate M4CResult.Failure(M4CServiceError.NotFound("Notification $id"))
            }
            val updated = current.items.map { if (it.id == id) it.copy(isMuted = isMuted) else it }
            M4CResult.Success(current.copy(items = updated))
        }

    companion object {
        fun defaultSnapshot(): NotificationsSnapshot = NotificationsSnapshot(
            items = listOf(
                NotificationInboxItem(
                    id = "notif-approval-1",
                    category = NotificationCategory.APPROVAL,
                    title = "Approve production release promotion",
                    body = "GOAT Coordinator requests biometric approval to promote build #6447.",
                    sourceLabel = "GOAT Coordinator",
                    machineName = "mac-studio",
                    ageLabel = "3m ago",
                    isRead = false,
                    isMuted = false,
                    deepLinkUri = "goat2://approval/dec_6447?thread=thr_release_6447",
                    requiresBiometricApproval = true,
                ),
                NotificationInboxItem(
                    id = "notif-mention-1",
                    category = NotificationCategory.MENTION,
                    title = "@jun mentioned in M4-C settings parity",
                    body = "Review requested on DiagnosticsRedactor secret scrubbing rules.",
                    sourceLabel = "CI Triage Bot",
                    machineName = "cc-linux-05",
                    ageLabel = "14m ago",
                    isRead = false,
                    isMuted = false,
                    deepLinkUri = "goat2://thread/thr_m4c_review",
                ),
                NotificationInboxItem(
                    id = "notif-pr-1",
                    category = NotificationCategory.MENTION,
                    title = "PR #6447 checks passed",
                    body = "All SwiftPM and Simulator checks are green on latest HEAD.",
                    sourceLabel = "GitHub Forge",
                    machineName = "mac-studio",
                    ageLabel = "42m ago",
                    isRead = true,
                    isMuted = false,
                    deepLinkUri = "goat2://pr/pr-6447",
                ),
                NotificationInboxItem(
                    id = "notif-run-1",
                    category = NotificationCategory.RUN_ALERT,
                    title = "gpu-worker-02 relay latency elevated",
                    body = "Route switched to Pen Relay (86ms). Tap to inspect machine diagnostics.",
                    sourceLabel = "Connection Supervisor",
                    machineName = "gpu-worker-02",
                    ageLabel = "1h ago",
                    isRead = true,
                    isMuted = true,
                    deepLinkUri = "goat2://machine/host-gpu-relay",
                ),
            ),
            isOffline = false,
        )
    }
}
