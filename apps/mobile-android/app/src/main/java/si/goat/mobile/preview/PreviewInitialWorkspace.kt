package si.goat.mobile.preview

import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.core.models.WorkspaceSnapshot

internal fun buildInitialWorkspace(): WorkspaceSnapshot {
    val inbox = PreviewFixtures.initialInboxItems
    val threads = PreviewFixtures.initialThreadsPageOne
    val activeHost = PreviewFixtures.initialHosts.first()
    return WorkspaceSnapshot(
        connectionState = CoreConnectionState.Connected(
            environmentId = activeHost.id,
            environmentName = activeHost.name,
            transportLabel = activeHost.endpointSummary,
            routeKind = activeHost.routeKind,
            latencyMs = activeHost.latencyMs,
        ),
        activeEnvironmentName = activeHost.name,
        accountInitial = "G",
        needsYouCount = inbox.count { it.bucket == InboxBucket.NEEDS_YOU },
        bots = PreviewFixtures.initialBots,
        threads = threads,
        inboxItems = inbox,
        librarySections = emptyList(),
        hosts = PreviewFixtures.initialHosts,
        threadPagination = ThreadPageCursor(nextCursor = "page-2", hasMore = true),
        cacheSummary = ClientCacheSummary(
            volatileBytes = 14_680_064L,
            cachedThreadsCount = threads.size,
            cachedMessagesCount = 86,
            durableMetadataPreserved = true,
        ),
        isOffline = false,
    )
}
