package si.goat.mobile.preview

import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotScheduleOutcome
import si.goat.mobile.core.models.BotScheduleSummary
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.features.threads.DiffPayload
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.features.threads.UserInputQuestion

/**
 * Deterministic in-memory fixtures used strictly by [PreviewGoatCoreClient] for automated unit
 * tests and explicit user-initiated Preview/Demo mode (never loaded on default app launch).
 */
internal object PreviewFixtures {
    val defaultModels: List<ComposerModelOption> = listOf(
        ComposerModelOption(
            id = "claude-sonnet-4",
            label = "Claude Sonnet 4",
            provider = "Anthropic",
            efforts = listOf("Standard", "High", "Max"),
            modes = listOf("Code", "Plan", "Ask"),
        ),
        ComposerModelOption(
            id = "gpt-6.3-astra",
            label = "GPT-6.3 Astra",
            provider = "OpenAI",
            efforts = listOf("Medium", "High", "Extra High"),
            modes = listOf("Code", "Review", "Plan"),
        ),
        ComposerModelOption(
            id = "gemini-4-neon",
            label = "Gemini 4 Neon",
            provider = "Google",
            efforts = listOf("Low", "Medium", "High"),
            modes = listOf("Code", "Research", "Plan"),
        ),
    )

    val defaultSuggestions: List<ComposerSuggestion> = listOf(
        ComposerSuggestion(
            id = "m-android",
            trigger = SuggestionTrigger.MENTION,
            insertText = "@android-builder ",
            title = "@android-builder",
            subtitle = "Android Compose build & verification bot",
        ),
        ComposerSuggestion(
            id = "m-reviewer",
            trigger = SuggestionTrigger.MENTION,
            insertText = "@security-auditor ",
            title = "@security-auditor",
            subtitle = "C4 privacy, keystore & contract reviewer",
        ),
        ComposerSuggestion(
            id = "m-file",
            trigger = SuggestionTrigger.MENTION,
            insertText = "@WorkspaceShell.kt ",
            title = "@WorkspaceShell.kt",
            subtitle = "apps/mobile-android/app/src/main/.../WorkspaceShell.kt",
        ),
        ComposerSuggestion(
            id = "s-plan",
            trigger = SuggestionTrigger.SLASH,
            insertText = "/plan ",
            title = "/plan",
            subtitle = "Draft a 4-layer implementation plan before editing",
        ),
        ComposerSuggestion(
            id = "s-review",
            trigger = SuggestionTrigger.SLASH,
            insertText = "/review ",
            title = "/review",
            subtitle = "Audit current diff for regressions and edge cases",
        ),
        ComposerSuggestion(
            id = "s-compact",
            trigger = SuggestionTrigger.SLASH,
            insertText = "/compact ",
            title = "/compact",
            subtitle = "Summarize thread history to reclaim context",
        ),
    )

    val initialHosts: List<HostConnectionSummary> = listOf(
        HostConnectionSummary(
            id = "host-mac-lan",
            name = "Mac Studio (Office)",
            routeKind = ConnectionRouteKind.DIRECT_LAN,
            endpointSummary = "192.168.1.42:8443 · LAN direct",
            isActive = true,
            isOnline = true,
            latencyMs = 4,
            activeBotCount = 3,
            activeThreadCount = 4,
        ),
        HostConnectionSummary(
            id = "host-cc03-ts",
            name = "cc-03 (Linux Builder)",
            routeKind = ConnectionRouteKind.TAILSCALE,
            endpointSummary = "cc-03.tailnet.ts.net · Tailscale",
            isActive = false,
            isOnline = true,
            latencyMs = 28,
            activeBotCount = 2,
            activeThreadCount = 3,
        ),
        HostConnectionSummary(
            id = "host-cloud-pen",
            name = "Cloud Hub EU",
            routeKind = ConnectionRouteKind.PEN_RELAY,
            endpointSummary = "pen-eu-1.goat.si · E2E relay",
            isActive = false,
            isOnline = true,
            latencyMs = 64,
            activeBotCount = 1,
            activeThreadCount = 2,
        ),
    )

    val initialBots: List<BotSummary> = listOf(
        BotSummary(
            id = "bot-android", rosterEnvironmentId = "host-mac-lan",
            name = "Android Release Bot",
            environmentName = "Mac Studio (Office)",
            status = BotRunStatus.RUNNING,
            statusDetail = "Running Gradle verification",
            activeThreadCount = 2,
            isOwnedByMe = true,
            roleSummary = "Builds Compose APKs, checks 16 KB alignment, and monitors PR checks.",
            defaultModelLabel = "Claude Sonnet 4",
            schedules = listOf(
                BotScheduleSummary(
                    id = "sched-nightly",
                    name = "Nightly APK + R8 audit",
                    cadenceLabel = "Daily 02:00 UTC",
                    nextRunLabel = "in 7h",
                    lastOutcome = BotScheduleOutcome.SUCCESS,
                ),
            ),
        ),
        BotSummary(
            id = "bot-triage", rosterEnvironmentId = "host-cc03-ts",
            name = "Inbox Triage Bot",
            environmentName = "cc-03 (Linux Builder)",
            status = BotRunStatus.NEEDS_ATTENTION,
            statusDetail = "Waiting on deploy approval",
            activeThreadCount = 1,
            isOwnedByMe = true,
            roleSummary = "Triages failing CI jobs and requests confirmation before retries.",
            defaultModelLabel = "GPT-6.3 Astra",
            schedules = listOf(
                BotScheduleSummary(
                    id = "sched-ci",
                    name = "PR check watcher",
                    cadenceLabel = "Every 15m",
                    nextRunLabel = "in 6m",
                    lastOutcome = BotScheduleOutcome.RUNNING,
                ),
            ),
        ),
        BotSummary(
            id = "bot-docs", rosterEnvironmentId = "host-cloud-pen",
            name = "Shared Fleet Docs Bot",
            environmentName = "Cloud Hub EU",
            status = BotRunStatus.IDLE,
            statusDetail = "Idle · synced 12m ago",
            activeThreadCount = 0,
            isOwnedByMe = false,
            roleSummary = "Team-owned bot syncing changelog entries across workspaces.",
            defaultModelLabel = "Gemini 4 Neon",
            schedules = listOf(
                BotScheduleSummary(
                    id = "sched-docs",
                    name = "Weekly changelog roll-up",
                    cadenceLabel = "Mon 09:00 UTC",
                    nextRunLabel = "in 3d",
                    lastOutcome = BotScheduleOutcome.PAUSED,
                    enabled = false,
                ),
            ),
        ),
    )

    val initialThreadsPageOne: List<ThreadSummary> = listOf(
        ThreadSummary(
            id = "thread-m3b",
            title = "M3-B Android 4-screen interactive MVP",
            projectName = "goat",
            threadCwd = "/workspace/goat",
            workspaceRoot = "/workspace/goat",
            canOpenTerminal = true,
            environmentName = "Mac Studio (Office)",
            updatedRelativeLabel = "2m",
            unreadCount = 2,
            needsAttention = true,
            isRunning = true,
            pullRequestState = PullRequestBadgeState.OPEN,
            pullRequestNumber = 6423,
            pullRequestUrl = "https://github.com/goat-si/goat/pull/6423",
            environmentId = "host-mac-lan",
            isPinned = true,
            isArchived = false,
            isOwnedByMe = true,
            botId = "bot-android",
            lastMessagePreview = "Waiting for approval to run release verification on preview flavor.",
            updatedEpochMs = 1_700_000_900_000L,
        ),
        ThreadSummary(
            id = "thread-pen-relay",
            title = "Pen relay reconnect jitter investigation",
            projectName = "goat",
            environmentName = "cc-03 (Linux Builder)",
            updatedRelativeLabel = "18m",
            unreadCount = 0,
            needsAttention = false,
            isRunning = false,
            pullRequestState = PullRequestBadgeState.MERGED,
            pullRequestNumber = 6396,
            pullRequestUrl = "https://github.com/goat-si/goat/pull/6396",
            environmentId = "host-cc03-ts",
            isPinned = false,
            isArchived = false,
            isOwnedByMe = true,
            botId = "bot-triage",
            lastMessagePreview = "Backoff capped at 15s with full jitter across mobile reconnects.",
            updatedEpochMs = 1_700_000_800_000L,
        ),
        ThreadSummary(
            id = "thread-fleet-sync",
            title = "Team release notes draft",
            projectName = "goat-docs",
            environmentName = "Cloud Hub EU",
            updatedRelativeLabel = "1h",
            unreadCount = 1,
            needsAttention = false,
            isRunning = false,
            environmentId = "host-cloud-pen",
            isPinned = false,
            isArchived = false,
            isOwnedByMe = false,
            botId = "bot-docs",
            lastMessagePreview = "Drafted v0.1.0 nightly summary for Android preview channel.",
            updatedEpochMs = 1_700_000_700_000L,
        ),
        ThreadSummary(
            id = "thread-archived-cutover",
            title = "Legacy SecureStore AES-GCM key verification",
            projectName = "goat",
            environmentName = "Mac Studio (Office)",
            updatedRelativeLabel = "2d",
            unreadCount = 0,
            needsAttention = false,
            isRunning = false,
            pullRequestState = PullRequestBadgeState.MERGED,
            pullRequestNumber = 6350,
            pullRequestUrl = "https://github.com/goat-si/goat/pull/6350",
            environmentId = "host-mac-lan",
            isPinned = false,
            isArchived = true,
            isOwnedByMe = true,
            lastMessagePreview = "Cutover migration verified on API 24-35.",
            updatedEpochMs = 1_700_000_500_000L,
        ),
    )

    val extraThreadsPageTwo: List<ThreadSummary> = listOf(
        ThreadSummary(
            id = "thread-fold-layout",
            title = "Foldable hinge & split-pane width audit",
            projectName = "goat",
            environmentName = "Mac Studio (Office)",
            updatedRelativeLabel = "4h",
            unreadCount = 0,
            needsAttention = false,
            isRunning = false,
            pullRequestState = PullRequestBadgeState.CLOSED,
            pullRequestNumber = 6312,
            pullRequestUrl = "https://github.com/goat-si/goat/pull/6312",
            environmentId = "host-mac-lan",
            isPinned = false,
            isArchived = false,
            isOwnedByMe = true,
            lastMessagePreview = "Confirmed 600dp rail and 840dp wide rail split thresholds.",
            updatedEpochMs = 1_700_000_600_000L,
        ),
        ThreadSummary(
            id = "thread-memory-trim",
            title = "TRIM_MEMORY_UI_HIDDEN cache eviction trace",
            projectName = "goat-core",
            environmentName = "cc-03 (Linux Builder)",
            updatedRelativeLabel = "6h",
            unreadCount = 0,
            needsAttention = false,
            isRunning = false,
            environmentId = "host-cc03-ts",
            isPinned = false,
            isArchived = false,
            isOwnedByMe = true,
            lastMessagePreview = "Verified ON_STOP WAL flush without false ON_PAUSE quiescence.",
            updatedEpochMs = 1_700_000_550_000L,
        ),
    )

    val initialInboxItems: List<InboxItem> = listOf(
        InboxItem(
            id = "appr-release-1",
            threadId = "thread-m3b",
            title = "Approve preview release build check",
            summary = "Android Release Bot wants to run assemblePreviewRelease and zipalign 16 KB check.",
            environmentName = "Mac Studio (Office)",
            kind = InboxItemKind.APPROVAL,
            createdRelativeLabel = "2m",
            requiresAction = true,
            bucket = InboxBucket.NEEDS_YOU,
            commandPreview = "./gradlew :app:assemblePreviewRelease && zipalign -c -P 16 -v 4 ...",
        ),
        InboxItem(
            id = "ask-privacy-1",
            threadId = "thread-m3b",
            title = "Choose target notification privacy default",
            summary = "Confirm lock-screen default before shipping preview APK to testers.",
            environmentName = "Mac Studio (Office)",
            kind = InboxItemKind.QUESTION,
            createdRelativeLabel = "5m",
            requiresAction = true,
            bucket = InboxBucket.NEEDS_YOU,
            questionPrompt = "Which lock-screen privacy level should be active on first launch?",
            answerOptions = listOf("Safe generic (Recommended)", "Thread title only"),
        ),
        InboxItem(
            id = "inbox-running-ci",
            threadId = "thread-m3b",
            title = "Running Robolectric suite across 3 flavors",
            summary = "18 of 24 unit tests complete on preview, dev, and production variants.",
            environmentName = "cc-03 (Linux Builder)",
            kind = InboxItemKind.RUN_ACTIVE,
            createdRelativeLabel = "1m",
            requiresAction = false,
            bucket = InboxBucket.RUNNING,
        ),
        InboxItem(
            id = "inbox-done-pen",
            threadId = "thread-pen-relay",
            title = "Pen relay backoff patch completed",
            summary = "PR #6396 passed all host checks and merged cleanly.",
            environmentName = "cc-03 (Linux Builder)",
            kind = InboxItemKind.RUN_DONE,
            createdRelativeLabel = "18m",
            requiresAction = false,
            bucket = InboxBucket.UNREAD_DONE,
            isRead = false,
        ),
        InboxItem(
            id = "inbox-snoozed-docs",
            threadId = "thread-fleet-sync",
            title = "Review nightly changelog summary",
            summary = "Snoozed until evening release window.",
            environmentName = "Cloud Hub EU",
            kind = InboxItemKind.MENTION,
            createdRelativeLabel = "1h",
            requiresAction = false,
            bucket = InboxBucket.SNOOZED,
            snoozedUntilLabel = "Today 18:00",
        ),
    )

    fun initialThreadDetails(): Map<String, ThreadDetailSnapshot> = mapOf(
        "thread-m3b" to ThreadDetailSnapshot(
            threadId = "thread-m3b",
            title = "M3-B Android 4-screen interactive MVP",
            projectName = "goat",
            environmentName = "Mac Studio (Office)",
            modelLabel = "Claude Sonnet 4",
            isStreaming = true,
            unreadBelowCount = 1,
            composerSelection = ComposerSelection("claude-sonnet-4", "Claude Sonnet 4", "High", "Code"),
            availableModels = defaultModels,
            suggestions = defaultSuggestions,
            hasMoreHistory = true,
            pendingApprovals = listOf(PendingApproval(
                requestId = "appr-release-1",
                kind = ProviderRequestKind.COMMAND,
                detail = "Run unsigned preview release build and 16 KB alignment check.",
            )),
            pendingUserInputs = listOf(PendingUserInput(
                requestId = "ask-privacy-1",
                dismissible = true,
                questions = listOf(UserInputQuestion(
                    id = "privacy",
                    header = "Notification privacy",
                    question = "Default lock-screen notification visibility?",
                    options = listOf(UserInputOption("Safe generic (Recommended)"), UserInputOption("Thread title only")),
                )),
            )),
            items = listOf(
                // Reverse layout: index 0 is newest (bottom of feed).
                ThreadFeedItem(
                    id = "msg-6",
                    kind = ThreadMessageKind.ASSISTANT,
                    authorLabel = "Android Release Bot",
                    body = "Streaming live verification summary:\n\n- Adaptive navigation thresholds (`<600dp`, `600..839dp`, `>=840dp`) verified.\n- All touch targets enforce `48dp` minimum bounds.\n",
                    timestampLabel = "now",
                    isStreaming = true,
                ),
                ThreadFeedItem(
                    id = "msg-3",
                    kind = ThreadMessageKind.DIFF,
                    authorLabel = "Diff preview",
                    body = "Updated adaptive workspace header and composer padding.",
                    timestampLabel = "3m",
                    diff = DiffPayload(
                        filePath = "apps/mobile-android/app/src/main/java/si/goat/mobile/ui/theme/GoatTokens.kt",
                        additions = 4,
                        deletions = 1,
                        hunkLines = listOf(
                            "@@ -274,4 +274,7 @@ object GoatTokens {",
                            " val MinTouchTarget: Dp = 48.dp",
                            "-val HeaderRowHeight: Dp = 48.dp",
                            "+val HeaderRowHeight: Dp = 52.dp",
                            "+val TabularFontFeature = \"tnum\"",
                        ),
                    ),
                ),
                ThreadFeedItem(
                    id = "msg-2",
                    kind = ThreadMessageKind.TOOL,
                    authorLabel = "Gradle Runner",
                    body = "Ran debug unit tests across preview, dev, and production flavors.",
                    timestampLabel = "4m",
                    toolCall = ToolCallPayload(
                        toolName = "run_command",
                        commandOrPath = "./gradlew :app:testDebugUnitTest --no-daemon",
                        summary = "3 flavors tested · 0 failures",
                        outputPreview = "> Task :app:testPreviewDebugUnitTest\n> Task :app:testDevDebugUnitTest\n> Task :app:testProductionDebugUnitTest\nBUILD SUCCESSFUL in 14s",
                        status = ToolCallStatus.SUCCEEDED,
                        durationLabel = "14.2s",
                    ),
                ),
                ThreadFeedItem(
                    id = "msg-1",
                    kind = ThreadMessageKind.USER,
                    authorLabel = "You",
                    body = "Build the full 4-screen Android MVP with `LazyColumn(reverseLayout = true)` and check https://github.com/goat-si/goat for M2-C parity.\n```kotlin\nval layout = WorkspaceWindowLayout.fromWidth(maxWidth)\n```",
                    timestampLabel = "6m",
                ),
            ),
        ),
        "thread-pen-relay" to ThreadDetailSnapshot(
            threadId = "thread-pen-relay",
            title = "Pen relay reconnect jitter investigation",
            environmentName = "cc-03 (Linux Builder)",
            modelLabel = "GPT-6.3 Astra",
            isStreaming = false,
            composerSelection = ComposerSelection(
                modelId = "gpt-6.3-astra",
                modelLabel = "GPT-6.3 Astra",
                effort = "High",
                mode = "Review",
            ),
            availableModels = defaultModels,
            suggestions = defaultSuggestions,
            items = listOf(
                ThreadFeedItem(
                    id = "pen-2",
                    kind = ThreadMessageKind.ASSISTANT,
                    authorLabel = "Inbox Triage Bot",
                    body = "Reconnect jitter is capped at 15s and verified across Wi-Fi to LTE handoffs.",
                    timestampLabel = "18m",
                ),
                ThreadFeedItem(
                    id = "pen-1",
                    kind = ThreadMessageKind.USER,
                    authorLabel = "You",
                    body = "Verify mobile reconnect backoff after network transitions.",
                    timestampLabel = "25m",
                ),
            ),
        ),
    )
}
