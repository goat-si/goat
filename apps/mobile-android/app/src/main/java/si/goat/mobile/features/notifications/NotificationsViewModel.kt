package si.goat.mobile.features.notifications

import java.util.concurrent.atomic.AtomicLong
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

    private val loadGeneration = AtomicLong(0L)

    private fun tryAcquireBusy(targetId: String): Boolean {
        var acquired = false
        _uiState.update { state ->
            acquired = false
            if (state.busyNotificationId != null) {
                state
            } else {
                acquired = true
                state.copy(busyNotificationId = targetId, actionErrorMessage = null)
            }
        }
        return acquired
    }

    fun load(preserveBanner: Boolean = false) {
        val gen = loadGeneration.incrementAndGet()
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
                    if (gen != loadGeneration.get()) return@launch
                    _uiState.update { it.copy(loadState = NotificationsLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration.get()) return@launch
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
        val item = _uiState.value.snapshot?.items?.firstOrNull { it.id == id } ?: return
        if (!tryAcquireBusy(id)) return
        val nextRead = !item.isRead
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.setNotificationRead(id, nextRead)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
                                loadState = NotificationsLoadState.Loaded(res.value),
                                statusBannerMessage = if (nextRead) "Marked as read." else "Marked as unread.",
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyNotificationId = null) }
            }
        }
    }

    fun markAllRead() {
        if (!tryAcquireBusy("__all__")) return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.markAllRead()) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
                                loadState = NotificationsLoadState.Loaded(res.value),
                                statusBannerMessage = "All notifications marked read.",
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyNotificationId = null) }
            }
        }
    }

    fun toggleMuted(id: String) {
        val item = _uiState.value.snapshot?.items?.firstOrNull { it.id == id } ?: return
        if (!tryAcquireBusy(id)) return
        val nextMuted = !item.isMuted
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.setNotificationMuted(id, nextMuted)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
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
            } finally {
                _uiState.update { it.copy(busyNotificationId = null) }
            }
        }
    }

    /**
     * Validates deep-link target and awaits mark-read fail-closed before updating `lastResolvedTarget`
     * or invoking `onResolved` (1:1 parity with iOS `NotificationsViewModel.openNotification`).
     */
    fun openNotification(id: String, onResolved: ((NotificationDeepLinkTarget) -> Unit)? = null) {
        val item = _uiState.value.snapshot?.items?.firstOrNull { it.id == id } ?: return
        if (!tryAcquireBusy(id)) return
        scope.launch {
            try {
                val target = when (val resolved = NotificationDeepLinkResolver.resolve(item.deepLinkUri)) {
                    is M4CResult.Failure -> {
                        _uiState.update {
                            it.copy(lastResolvedTarget = null, actionErrorMessage = resolved.error.message)
                        }
                        return@launch
                    }
                    is M4CResult.Success -> resolved.value
                }

                if (!item.isRead) {
                    loadGeneration.incrementAndGet()
                    when (val readRes = service.setNotificationRead(id, isRead = true)) {
                        is M4CResult.Failure -> {
                            _uiState.update {
                                it.copy(lastResolvedTarget = null, actionErrorMessage = readRes.error.message)
                            }
                            return@launch
                        }
                        is M4CResult.Success -> {
                            loadGeneration.incrementAndGet()
                            _uiState.update { it.copy(loadState = NotificationsLoadState.Loaded(readRes.value)) }
                        }
                    }
                }

                _uiState.update {
                    it.copy(
                        lastResolvedTarget = target,
                        statusBannerMessage = "Opening ${target.canonicalRouteDescription}",
                    )
                }
                onResolved?.invoke(target)
            } finally {
                _uiState.update { it.copy(busyNotificationId = null) }
            }
        }
    }
}
