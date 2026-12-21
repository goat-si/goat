package si.goat.mobile.features.inbox

import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.transport.FleetStatus

/**
 * `S3-02` Offline / Connecting / Auth-Expired host exclusion for Inbox (RN connected-host
 * `needsYou` rule & iOS `InboxParity.swift` parity).
 * Excludes items belonging to known offline, connecting, sleeping, switched-off, errored, or
 * auth-expired hosts so stale items never inflate Inbox counts or appear as active cards.
 */
fun inboxFleetStatusIsOffline(status: FleetStatus): Boolean = status != FleetStatus.ONLINE

fun inboxHostIsOffline(host: HostConnectionSummary): Boolean {
    if (!host.isOnline) return true
    if (host.authExpired) return true
    if (host.routeKind == ConnectionRouteKind.OFFLINE) return true
    val status = host.fleetStatus
    if (status != null) return inboxFleetStatusIsOffline(status)
    return false
}

fun inboxLiveQueueItems(
    items: List<InboxQueueItem>,
    hosts: List<HostConnectionSummary>,
): List<InboxQueueItem> {
    if (hosts.isEmpty() || items.isEmpty()) return items
    val offlineById = HashMap<String, Boolean>(hosts.size * 2)
    for (host in hosts) {
        if (host.id.isNotBlank() && host.id !in offlineById) {
            offlineById[host.id] = inboxHostIsOffline(host)
        }
    }
    return items.filter { item ->
        val envOffline = item.environmentId?.takeIf { it.isNotBlank() }?.let { offlineById[it] }
        val machineOffline = item.machineId.takeIf { it.isNotBlank() }?.let { offlineById[it] }
        when {
            envOffline == true || machineOffline == true -> false
            else -> true
        }
    }
}

fun inboxLiveWorkspaceItems(
    items: List<InboxItem>,
    hosts: List<HostConnectionSummary>,
): List<InboxItem> {
    if (hosts.isEmpty() || items.isEmpty()) return items
    val offlineById = HashMap<String, Boolean>(hosts.size * 2)
    val offlineByName = HashMap<String, Boolean>(hosts.size * 2)
    for (host in hosts) {
        val offline = inboxHostIsOffline(host)
        if (host.id.isNotBlank() && host.id !in offlineById) {
            offlineById[host.id] = offline
        }
        if (host.name.isNotBlank()) {
            // If two hosts share a name, keep online unless all matching hosts are offline.
            val prev = offlineByName[host.name]
            offlineByName[host.name] = if (prev == null) offline else (prev && offline)
        }
    }
    return items.filter { item ->
        val parsedEnvId = HostScopedThreadId.parse(item.threadId).environmentId.trim()
        val idOffline = parsedEnvId.takeIf { it.isNotEmpty() }?.let { offlineById[it] }
        if (idOffline != null) return@filter !idOffline
        val nameOffline = item.environmentName.trim().takeIf { it.isNotEmpty() }?.let { offlineByName[it] }
        nameOffline != true
    }
}

/**
 * Authoritative connected-host Inbox actionable badge count (`S3-02`): excludes offline,
 * connecting, and auth-expired hosts as well as parent-agent-routed items.
 */
fun inboxLiveActionableBadgeCount(
    snapshot: InboxQueueSnapshot,
    hosts: List<HostConnectionSummary>,
): Int = inboxLiveQueueItems(snapshot.items, hosts).count { !it.routedToAgent }
