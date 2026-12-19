package si.goat.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot
import si.goat.mobile.features.agentawareness.BackgroundStatusIcon
import si.goat.mobile.features.agentawareness.BackgroundTask
import si.goat.mobile.features.agentawareness.CapsuleStopAction
import si.goat.mobile.features.agentawareness.CapsuleStopKind
import si.goat.mobile.features.agentawareness.ComposerTriggerKind
import si.goat.mobile.features.agentawareness.ComposerTriggerMenu
import si.goat.mobile.features.agentawareness.ComposerTriggerMenuLogic
import si.goat.mobile.features.agentawareness.ConnectionPhase
import si.goat.mobile.features.agentawareness.FloatingWorkingStatus
import si.goat.mobile.features.agentawareness.FloatingWorkingStatusProducer
import si.goat.mobile.features.agentawareness.MentionKind
import si.goat.mobile.features.agentawareness.RunStopState
import si.goat.mobile.features.agentawareness.SlashCommandContext
import si.goat.mobile.features.agentawareness.SubagentEntry
import si.goat.mobile.features.agentawareness.SubagentFloatingCapsule
import si.goat.mobile.features.agentawareness.SubagentRoster
import si.goat.mobile.features.agentawareness.SubagentStatus
import si.goat.mobile.features.agentawareness.TriggerCandidate
import si.goat.mobile.features.agentawareness.TurnRun
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Headless Light/Dark renders for Wave 12G N4 Agent Awareness surfaces:
 * - Capsule states (working + agents counter, background waiting/PR watch/running icons,
 *   queue segment, stop / force stop, connection, compacting)
 * - Composer trigger menu (slash Skills section with 220dp cap + Dismiss suggestions; error row with Retry search)
 * - ThreadAgents sheet (populated rows, empty state) inside GoatNavigationHost
 * - ThreadBackgroundWork sheet (populated rows, empty state) inside GoatNavigationHost
 *
 * Skipped unless `W12G_RENDER_DIR` is set.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class Wave12GHeadlessRenderTest {

    @Test
    fun rendersAgentAwarenessStatesInLightAndDark() {
        val outDir = Wave12GN4RenderHarness.requireRenderDir()
        renderCapsuleStates(outDir)
        renderComposerSlashSkills(outDir)
        renderComposerErrorRetry(outDir)
        renderThreadAgentsPopulated(outDir)
        renderThreadAgentsEmpty(outDir)
        renderThreadBackgroundWorkPopulated(outDir)
        renderThreadBackgroundWorkEmpty(outDir)
    }

    private fun renderCapsuleStates(outDir: File) {
        val nowMs = 1_700_000_042_000L
        val workingTurn = SubagentRoster.derive(
            listOf(TurnRun(id = "r1", ordinal = 1, startedAtMs = nowMs - 42_000L, active = true)),
            listOf(
                SubagentEntry("a1", "Code reviewer", "r1", SubagentStatus.RUNNING, nowMs - 20_000L, nowMs),
                SubagentEntry("a2", "Test runner", "r1", SubagentStatus.COMPLETED, nowMs - 30_000L, nowMs - 5_000L),
            ),
        )
        val workingPill = SubagentRoster.pillSegment(workingTurn)
        val bgStopAction = CapsuleStopAction(
            kind = CapsuleStopKind.BACKGROUND_STOP,
            label = "Stop",
            accessibilityLabel = "Stop background work",
            enabled = true,
            runId = null,
        )
        val stoppingStatus = FloatingWorkingStatusProducer.stopFloatingStatus(
            runStop = RunStopState(runId = "r1", unresponsive = false, forceStopSupported = true),
            canOperate = true,
            stopping = true,
        )
        val forceStopStatus = FloatingWorkingStatusProducer.stopFloatingStatus(
            runStop = RunStopState(runId = "r1", unresponsive = true, forceStopSupported = true, canForceStop = true),
            canOperate = true,
            stopping = false,
        )
        val bgWaiting = FloatingWorkingStatus.Background(
            label = "Waiting on 1 agent",
            icon = BackgroundStatusIcon.HOURGLASS,
            accessibilityLabel = "Waiting on 1 agent",
            action = bgStopAction,
        )
        val bgPrWatch = FloatingWorkingStatus.Background(
            label = "Watching PR #42",
            icon = BackgroundStatusIcon.EYE,
            accessibilityLabel = "Watching PR #42",
            action = bgStopAction,
        )
        val bgRunning = FloatingWorkingStatus.Background(
            label = "Running in background",
            icon = BackgroundStatusIcon.TERMINAL,
            accessibilityLabel = "Running in background",
            action = bgStopAction,
        )
        val connectionStatus = FloatingWorkingStatusProducer.connectionFloatingStatus(
            connectionState = ConnectionPhase.AVAILABLE,
            environmentLabel = "Mac Studio",
        )

        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "capsule-states",
            afterSettle = {
                assertShows("Waiting on 1 agent")
                assertShows("Watching PR #42")
                assertShows("Running in background")
                assertShows("2 queued")
                assertShows("Force stop")
                assertShows("Mac Studio is not connected")
                assertShows("Compacting")
            },
        ) {
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    Column(
                        modifier = Modifier.fillMaxSize().statusBarsPadding().padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(14.dp),
                    ) {
                        SubagentFloatingCapsule(
                            status = FloatingWorkingStatus.Working(nowMs - 42_000L),
                            pill = workingPill,
                            queuedCount = 2,
                            showScrollToEnd = true,
                            nowMs = nowMs,
                            onOpenAgents = {},
                            onOpenQueue = {},
                            onScrollToEnd = {},
                        )
                        SubagentFloatingCapsule(
                            status = bgWaiting,
                            pill = null,
                            nowMs = nowMs,
                            onOpenBackgroundWork = {},
                            onStop = {},
                        )
                        SubagentFloatingCapsule(
                            status = bgPrWatch,
                            pill = null,
                            nowMs = nowMs,
                            onOpenBackgroundWork = {},
                            onStop = {},
                        )
                        SubagentFloatingCapsule(
                            status = bgRunning,
                            pill = null,
                            nowMs = nowMs,
                            onOpenBackgroundWork = {},
                            onStop = {},
                        )
                        SubagentFloatingCapsule(
                            status = stoppingStatus,
                            pill = null,
                            nowMs = nowMs,
                            onStop = {},
                        )
                        SubagentFloatingCapsule(
                            status = forceStopStatus,
                            pill = null,
                            nowMs = nowMs,
                            onStop = {},
                        )
                        SubagentFloatingCapsule(
                            status = connectionStatus,
                            pill = null,
                            nowMs = nowMs,
                            onReconnect = {},
                        )
                        SubagentFloatingCapsule(
                            status = FloatingWorkingStatus.Compacting,
                            pill = null,
                            nowMs = nowMs,
                        )
                    }
                }
            }
            content
        }
    }

    private fun renderComposerSlashSkills(outDir: File) {
        val ctx = SlashCommandContext(
            atMessageStart = false,
            offersBoard = false,
            offersPlanMode = false,
            offersFork = false,
            offersClear = false,
            offersSideChat = false,
        )
        val skills = listOf(
            TriggerCandidate("skill:cxc-dev", MentionKind.SKILL, "cxc-dev", "Implementation loop", "$" + "cxc-dev"),
            TriggerCandidate("skill:goat2", MentionKind.SKILL, "goat2", "GOAT 2 design and build rules", "$" + "goat2"),
            TriggerCandidate("skill:dev-design", MentionKind.SKILL, "dev-design", "UI direction and polish", "$" + "dev-design"),
            TriggerCandidate("skill:test-mobile", MentionKind.SKILL, "test-mobile", "Paired mobile verification", "$" + "test-mobile"),
        )
        val combinedSections = ComposerTriggerMenuLogic.slashCommands("", ctx, skills = skills)
        val skillSections = ComposerTriggerMenuLogic.slashCommands("skill", ctx, skills = skills)
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "composer-slash-skills",
            afterSettle = {
                assertShows("Commands")
                assertShows("Skills")
                assertShows("/skill:cxc-dev")
                assertShows("Dismiss suggestions")
            },
        ) {
            val content: @Composable () -> Unit = {
                Column(
                    modifier = Modifier.fillMaxSize().statusBarsPadding().padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(20.dp),
                ) {
                    ComposerTriggerMenu(
                        sections = combinedSections,
                        emptyMessage = null,
                        onSelect = {},
                        triggerKind = ComposerTriggerKind.SLASH_COMMAND,
                        onDismiss = {},
                    )
                    ComposerTriggerMenu(
                        sections = skillSections,
                        emptyMessage = null,
                        onSelect = {},
                        triggerKind = ComposerTriggerKind.SLASH_COMMAND,
                        onDismiss = {},
                    )
                }
            }
            content
        }
    }

    private fun renderComposerErrorRetry(outDir: File) {
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "composer-error-retry",
            afterSettle = {
                assertShows("Could not load pull requests.")
                assertShows("Retry search")
                assertShows("Dismiss suggestions")
            },
        ) {
            val content: @Composable () -> Unit = {
                Column(
                    modifier = Modifier.fillMaxSize().statusBarsPadding().padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(20.dp),
                ) {
                    ComposerTriggerMenu(
                        sections = emptyList(),
                        emptyMessage = null,
                        onSelect = {},
                        error = "Could not load pull requests.",
                        triggerKind = ComposerTriggerKind.PULL_REQUEST,
                        onDismiss = {},
                        onRetrySearch = {},
                    )
                    ComposerTriggerMenu(
                        sections = listOf(ComposerTriggerMenuLogic.bareAtCategories()),
                        emptyMessage = null,
                        onSelect = {},
                        error = "Workspace file search timed out.",
                        triggerKind = ComposerTriggerKind.PATH,
                        onDismiss = {},
                        onRetrySearch = {},
                    )
                }
            }
            content
        }
    }

    private fun renderThreadAgentsPopulated(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "thread-agents-populated",
            route = GoatRoute.ThreadAgents(GoatThreadRef("env-studio", "thread-m3b")),
            afterSettle = {
                assertShows("Agents")
                assertShows("Code reviewer")
                assertShows("Test runner")
            },
        )
    }

    private fun renderThreadAgentsEmpty(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "thread-agents-empty",
            route = GoatRoute.ThreadAgents(GoatThreadRef("env-studio", "thread-empty")),
            coreClientFactory = { EmptyAwarenessCoreClient() },
            afterSettle = {
                assertShows("Agents")
                assertShows("No agents in this turn.")
            },
        )
    }

    private fun renderThreadBackgroundWorkPopulated(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "thread-background-work-populated",
            route = GoatRoute.ThreadBackgroundWork(GoatThreadRef("env-studio", "thread-m3b")),
            coreClientFactory = { RichBackgroundWorkCoreClient() },
            afterSettle = {
                assertShows("Background work")
                assertShows("Code reviewer")
                assertShows("Watch PR #42 checks")
                assertShows("Gradle unit tests")
            },
        )
    }

    private fun renderThreadBackgroundWorkEmpty(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "thread-background-work-empty",
            route = GoatRoute.ThreadBackgroundWork(GoatThreadRef("env-studio", "thread-empty")),
            coreClientFactory = { EmptyAwarenessCoreClient() },
            afterSettle = {
                assertShows("Background work")
                assertShows("Nothing running in the background.")
            },
        )
    }
}

private class EmptyAwarenessCoreClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    override suspend fun loadThreadAgentAwareness(threadId: String): CoreValueResult<ThreadAgentAwarenessSnapshot> =
        CoreValueResult.Success(ThreadAgentAwarenessSnapshot(threadId = threadId, canOperate = true))
}

private class RichBackgroundWorkCoreClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    override suspend fun loadThreadAgentAwareness(threadId: String): CoreValueResult<ThreadAgentAwarenessSnapshot> {
        val snapshot = (base.loadThreadAgentAwareness(threadId) as CoreValueResult.Success).value
        return CoreValueResult.Success(
            snapshot.copy(
                backgroundTasks = listOf(
                    BackgroundTask(
                        id = "bg-review",
                        label = "Code reviewer",
                        kind = "subagent",
                        childThreadId = "thread-child-review",
                        waiting = true,
                    ),
                    BackgroundTask(
                        id = "pull-request-watch:42",
                        label = "Watch PR #42 checks",
                        kind = "monitor",
                        childThreadId = null,
                        waiting = false,
                    ),
                    BackgroundTask(
                        id = "bg-gradle",
                        label = "Gradle unit tests",
                        kind = "command",
                        childThreadId = null,
                        waiting = false,
                    ),
                ),
            ),
        )
    }
}
