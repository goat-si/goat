package si.goat.mobile.core

/** Builds the deterministic initial [WorkspaceSnapshot] for [PreviewGoatCoreClient]. */
internal fun buildPreviewInitialWorkspace(): WorkspaceSnapshot {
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
        librarySections = listOf(
            LibrarySectionSummary(
                LibrarySectionId.NOTES,
                "Notes",
                "Shared project notes and drafts",
                4,
            ),
            LibrarySectionSummary(
                LibrarySectionId.ARTIFACTS,
                "Artifacts",
                "Saved reports, diagrams, and previews",
                7,
            ),
            LibrarySectionSummary(
                LibrarySectionId.PULL_REQUESTS,
                "Pull Requests",
                "Open reviews and merge checks",
                2,
            ),
            LibrarySectionSummary(
                LibrarySectionId.MEDIA_STUDIO,
                "Media Studio",
                "Generated images and captures",
                3,
            ),
            LibrarySectionSummary(
                LibrarySectionId.USAGE,
                "Usage",
                "Provider quotas and token ledger",
                null,
            ),
            LibrarySectionSummary(
                LibrarySectionId.ARCHIVE,
                "Archive",
                "Archived threads across environments",
                threads.count { it.isArchived },
            ),
        ),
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

/** Builds the initial [ThreadDetailSnapshot] created by [PreviewGoatCoreClient.launchBotQuickPrompt]. */
internal fun buildBotQuickPromptThreadSnapshot(
    threadId: String,
    title: String,
    bot: BotSummary,
    prompt: String,
    replyId: String,
    promptId: String,
): ThreadDetailSnapshot = ThreadDetailSnapshot(
    threadId = threadId,
    title = title,
    environmentName = bot.environmentName,
    modelLabel = bot.defaultModelLabel,
    isStreaming = true,
    availableModels = PreviewFixtures.defaultModels,
    suggestions = PreviewFixtures.defaultSuggestions,
    items = listOf(
        ThreadFeedItem(
            id = replyId,
            kind = ThreadMessageKind.ASSISTANT,
            authorLabel = bot.name,
            body = "Started run for: $prompt",
            timestampLabel = "now",
            isStreaming = true,
        ),
        ThreadFeedItem(
            id = promptId,
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = prompt,
            timestampLabel = "now",
        ),
    ),
)
