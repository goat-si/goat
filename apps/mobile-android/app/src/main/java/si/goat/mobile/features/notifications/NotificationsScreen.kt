package si.goat.mobile.features.notifications

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.NotificationsOff
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.settings.BindM4CCallbackSlot
import si.goat.mobile.features.settings.rememberM4CRetainedViewModel
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private const val DEEP_LINK_SLOT = "notifications:onOpenDeepLink"

@Composable
fun NotificationsScreen(
    service: NotificationsService,
    onNavigateBack: (() -> Unit)? = null,
    onOpenDeepLink: ((NotificationDeepLinkTarget) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val handle = rememberM4CRetainedViewModel(
        storeKey = "m4c:notifications",
        serviceKey = service,
    ) { scope, _ ->
        NotificationsViewModel(service = service, scope = scope)
    }
    BindM4CCallbackSlot(holder = handle.holder, slotName = DEEP_LINK_SLOT, value = onOpenDeepLink)
    val viewModel = handle.viewModel
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.loadState is NotificationsLoadState.Idle) {
            viewModel.load()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (onNavigateBack != null) {
                IconButton(onClick = onNavigateBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
                }
            }
            Text(
                text = "Notifications",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .semantics { heading() },
            )
            // PHIL-04: Keep header action silhouette invariant; dim in place when no unread notifications remain.
            val hasUnread = (state.snapshot?.unreadCount ?: 0) > 0
            TextButton(
                onClick = viewModel::markAllRead,
                enabled = hasUnread && state.busyNotificationId == null,
                modifier = Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics {
                        contentDescription = if (hasUnread) {
                            "Mark all notifications read"
                        } else {
                            "All notifications are already read"
                        }
                    },
            ) {
                Text(
                    text = "Mark All Read",
                    style = MaterialTheme.typography.labelMedium,
                    color = if (hasUnread) colors.foreground else colors.foregroundMuted,
                )
            }
            IconButton(onClick = { viewModel.load() }, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh notifications", tint = colors.foreground)
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val load = state.loadState) {
            is NotificationsLoadState.Idle, is NotificationsLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Notifications,
                    headline = "Loading approvals and mentions",
                    detail = "Syncing unread alerts and deep-link route targets.",
                    isLoading = true,
                )
            }
            is NotificationsLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Could not load notifications",
                    detail = load.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = { viewModel.load() },
                )
            }
            is NotificationsLoadState.Loaded -> {
                val snapshot = load.snapshot
                Column(
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    GoatSearchField(
                        query = state.searchQuery,
                        placeholder = "Search notifications or hosts",
                        onQueryChange = viewModel::updateSearchQuery,
                    )
                    Row(
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        NotificationsFilterOption.entries.forEach { option ->
                            val count = when (option) {
                                NotificationsFilterOption.UNREAD -> snapshot.unreadCount
                                NotificationsFilterOption.MUTED -> snapshot.mutedCount
                                else -> null
                            }
                            GoatFilterPill(
                                label = option.label,
                                count = count,
                                selected = state.filter == option,
                                onClick = { viewModel.selectFilter(option) },
                            )
                        }
                    }
                }
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    if (snapshot.isOffline) {
                        item(key = "offline", contentType = "banner") {
                            GoatFeedbackBanner(
                                message = "Offline — showing cached notifications; read/mute changes sync on reconnect.",
                                isWarning = true,
                            )
                        }
                    }
                    state.actionErrorMessage?.let { err ->
                        item(key = "error", contentType = "banner") { GoatFeedbackBanner(message = err, isDanger = true) }
                    } ?: state.statusBannerMessage?.let { msg ->
                        item(key = "banner", contentType = "banner") { GoatFeedbackBanner(message = msg) }
                    }

                    val items = state.filteredItems
                    if (items.isEmpty()) {
                        item(key = "empty", contentType = "empty") {
                            GoatStateCard(
                                icon = if (state.filter == NotificationsFilterOption.MUTED) {
                                    Icons.Rounded.NotificationsOff
                                } else {
                                    Icons.Rounded.Notifications
                                },
                                headline = if (state.filter == NotificationsFilterOption.MUTED) {
                                    "No muted notifications"
                                } else {
                                    "All caught up"
                                },
                                detail = if (state.filter == NotificationsFilterOption.MUTED) {
                                    "Muted sources appear here so you can unmute them anytime."
                                } else {
                                    "No notifications match this filter right now."
                                },
                                primaryLabel = if (state.filter == NotificationsFilterOption.ALL && state.searchQuery.isEmpty()) {
                                    null
                                } else {
                                    "Reset filters"
                                },
                                onPrimaryClick = if (state.filter == NotificationsFilterOption.ALL && state.searchQuery.isEmpty()) {
                                    null
                                } else {
                                    viewModel::resetFilters
                                },
                            )
                        }
                    } else {
                        items(items, key = { it.id }, contentType = { "notification" }) { item ->
                            NotificationInboxCard(
                                item = item,
                                isBusy = state.busyNotificationId != null,
                                onOpen = {
                                    val deepLinkSlot = handle.holder?.slot<(NotificationDeepLinkTarget) -> Unit>(DEEP_LINK_SLOT)
                                    viewModel.openNotification(item.id) { target ->
                                        deepLinkSlot?.get()?.invoke(target)
                                    }
                                },
                                onToggleRead = { viewModel.toggleRead(item.id) },
                                onToggleMute = { viewModel.toggleMuted(item.id) },
                            )
                        }
                    }
                }
            }
        }
    }
}
