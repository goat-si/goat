package si.goat.mobile.features.notifications

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.M4CResult

class NotificationsViewModel(
    private val service: NotificationsService,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(NotificationsUiState())
    val uiState: StateFlow<NotificationsUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L

    fun load(preserveBanner: Boolean = false) {
        val gen = ++loadGeneration
        _uiState.update {
            it.copy(
                loadState = NotificationsLoadState.Loading,
                actionErrorMessage = null,
                statusBannerMessage = if (preserveBanner) it.statusBannerMessage else null,
            )
        }
        scope.launch {
            when (val res = service.loadNotifications()) {
                is M4CResult.Failure -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = NotificationsLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = NotificationsLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun selectFilter(option: NotificationsFilterOption) {
        _uiState.update { it.copy(filter = option) }
    }

    fun updateSearchQuery(query: String) {
        _uiState.update { it.copy(searchQuery = query) }
    }

    fun resetFilters() {
        _uiState.update { it.copy(filter = NotificationsFilterOption.ALL, searchQuery = "") }
    }

    fun toggleRead(id: String) {
        val state = _uiState.value
        if (state.busyNotificationId != null) return
        val item = state.snapshot?.items?.firstOrNull { it.id == id } ?: return
        val nextRead = !item.isRead
        _uiState.update { it.copy(busyNotificationId = id, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setNotificationRead(id, nextRead)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyNotificationId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyNotificationId = null,
                        loadState = NotificationsLoadState.Loaded(res.value),
                        statusBannerMessage = if (nextRead) "Marked as read." else "Marked as unread.",
                    )
                }
            }
        }
    }

    fun markAllRead() {
        if (_uiState.value.busyNotificationId != null) return
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = service.markAllRead()) {
                is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        loadState = NotificationsLoadState.Loaded(res.value),
                        statusBannerMessage = "All notifications marked read.",
                    )
                }
            }
        }
    }

    fun toggleMuted(id: String) {
        val state = _uiState.value
        if (state.busyNotificationId != null) return
        val item = state.snapshot?.items?.firstOrNull { it.id == id } ?: return
        val nextMuted = !item.isMuted
        _uiState.update { it.copy(busyNotificationId = id, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setNotificationMuted(id, nextMuted)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyNotificationId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyNotificationId = null,
                        loadState = NotificationsLoadState.Loaded(res.value),
                        statusBannerMessage = if (nextMuted) {
                            "Muted alerts from ${item.sourceLabel}. Unmute anytime under Muted."
                        } else {
                            "Unmuted alerts from ${item.sourceLabel}."
                        },
                    )
                }
            }
        }
    }

    fun openNotification(id: String, onResolved: ((NotificationDeepLinkTarget) -> Unit)? = null) {
        val item = _uiState.value.snapshot?.items?.firstOrNull { it.id == id } ?: return
        _uiState.update { it.copy(actionErrorMessage = null) }
        when (val resolved = NotificationDeepLinkResolver.resolve(item.deepLinkUri)) {
            is M4CResult.Failure -> _uiState.update {
                it.copy(lastResolvedTarget = null, actionErrorMessage = resolved.error.message)
            }
            is M4CResult.Success -> {
                val target = resolved.value
                _uiState.update {
                    it.copy(
                        lastResolvedTarget = target,
                        statusBannerMessage = "Opening ${target.canonicalRouteDescription}",
                    )
                }
                if (!item.isRead) {
                    scope.launch {
                        when (val res = service.setNotificationRead(id, isRead = true)) {
                            is M4CResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.error.message) }
                            is M4CResult.Success -> _uiState.update {
                                it.copy(loadState = NotificationsLoadState.Loaded(res.value))
                            }
                        }
                    }
                }
                onResolved?.invoke(target)
            }
        }
    }
}
