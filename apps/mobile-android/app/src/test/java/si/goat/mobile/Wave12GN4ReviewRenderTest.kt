package si.goat.mobile

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LiveDecisionInboxSnapshot
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.reviewdecisions.DecisionEnvironment
import si.goat.mobile.features.reviewdecisions.DecisionInboxEntry
import si.goat.mobile.features.reviewdecisions.DecisionHistoryPage
import si.goat.mobile.features.reviewdecisions.DecisionHistoryQuery
import si.goat.mobile.features.reviewdecisions.DecisionHistoryScreen
import si.goat.mobile.features.reviewdecisions.DecisionProjectScope
import si.goat.mobile.features.reviewdecisions.PRInlineReviewScreen
import si.goat.mobile.features.reviewdecisions.PreviewReviewDecisionsRepository
import si.goat.mobile.features.reviewdecisions.ReviewAndDecisionsViewModel
import si.goat.mobile.features.reviewdecisions.ReviewCommentImageAttachment
import si.goat.mobile.features.reviewdecisions.ReviewDiffParser
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Headless Light/Dark renders for Wave 12G N4 Review & Decisions surfaces:
 * - PR inline review with sticky range bar (`Select range end` + `Cancel`)
 * - Add Comment sheet with highlighted selected-lines preview and an attached image chip
 * - Decision inbox (`SettingsDecisionInbox`) with filter menu open (Environments + Projects),
 *   error banner, and unpaired state (`Pair a machine` gated by `LocalGoatNavigator`)
 * - Decisions (`LiveDecisionsScreen`) with items and empty state inside `GoatNavigationHost`
 *
 * Skipped unless `W12G_RENDER_DIR` is set.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class Wave12GN4ReviewRenderTest {

    private val demoPatch = listOf(
        "@@ -12,6 +12,7 @@ fun SubagentFloatingCapsule()",
        "     val colors = GoatTheme.colors",
        "-    val shape = RoundedCornerShape(14.dp)",
        "-    Divider()",
        "+    val shape = RoundedCornerShape(50)",
        "+    // one capsule, flat segments",
        "+    Surface(shape = shape) {",
        "     Row {",
        "         CounterSegment(pill)",
        "         StopSegment(stop)",
    ).joinToString("\n")

    @Test
    fun rendersReviewAndDecisionStatesInLightAndDark() {
        val outDir = Wave12GN4RenderHarness.requireRenderDir()
        renderPrInlineReviewRangeBar(outDir)
        renderPrCommentSheetWithPreviewAndImage(outDir)
        renderDecisionInboxFilterMenu(outDir)
        renderDecisionInboxError(outDir)
        renderDecisionInboxUnpaired(outDir)
        renderLiveDecisionsWithItems(outDir)
        renderLiveDecisionsEmpty(outDir)
        renderDecisionInboxEntryRow(outDir)
    }

    private fun renderPrInlineReviewRangeBar(outDir: File) {
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "pr-inline-review-range-bar",
            afterSettle = {
                assertShows("Select range end")
                assertShows("Cancel")
            },
        ) {
            val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
            vm.loadReview(
                sectionId = "git:branch-range",
                sectionTitle = "Changes",
                files = listOf(ReviewDiffParser.parseFilePatch("f1", "SubagentFloatingCapsule.kt", demoPatch)),
            )
            vm.longPressLine("SubagentFloatingCapsule.kt", 1)
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    PRInlineReviewScreen(vm, Modifier.statusBarsPadding())
                }
            }
            content
        }
    }

    private fun renderPrCommentSheetWithPreviewAndImage(outDir: File) {
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "pr-comment-sheet-image-chip",
            afterSettle = {
                expandTopmostSheet()
                assertShows("Add Comment")
                assertShows("capsule-spec.png")
                assertShows("Comment")
            },
        ) {
            val vm = ReviewAndDecisionsViewModel(PreviewReviewDecisionsRepository())
            vm.loadReview(
                sectionId = "git:branch-range",
                sectionTitle = "Changes",
                files = listOf(ReviewDiffParser.parseFilePatch("f1", "SubagentFloatingCapsule.kt", demoPatch)),
            )
            vm.longPressLine("SubagentFloatingCapsule.kt", 1)
            vm.tapLine("SubagentFloatingCapsule.kt", 3)
            vm.openComposer()
            vm.updateComment("Keep one capsule shape with flat segments.")
            vm.addPickedCommentImages(
                listOf(
                    ReviewCommentImageAttachment(
                        id = "att-preview-1",
                        name = "capsule-spec.png",
                        mimeType = "image/png",
                        sizeBytes = 42_180L,
                        fileUri = "content://preview/capsule-spec.png",
                    ),
                ),
            )
            val navigator = Wave12GN4RenderHarness.workspaceNavigator()
            val content: @Composable () -> Unit = {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    PRInlineReviewScreen(vm, Modifier.statusBarsPadding())
                }
            }
            content
        }
    }

    private fun renderDecisionInboxFilterMenu(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "decision-inbox-filter-menu",
            route = route,
            coreClientFactory = { MultiEnvDecisionCoreClient() },
            afterSettle = {
                assertShows("Decision inbox")
                click("Filter settings environments and projects")
                assertShows("Settings scope")
                assertShows("All environments")
                assertShows("All projects")
            },
        )
    }

    private fun renderDecisionInboxError(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "decision-inbox-error",
            route = route,
            coreClientFactory = { FailingDecisionHistoryCoreClient() },
            afterSettle = {
                assertShows("Decision inbox")
                assertShows("Host connection timed out while fetching decisions.")
            },
        )
    }

    private fun renderDecisionInboxUnpaired(outDir: File) {
        val route = checkNotNull(GoatRoute.settingsPageRoute(GoatRouteName.SettingsDecisionInbox))
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "decision-inbox-unpaired",
            route = route,
            coreClientFactory = { UnpairedDecisionCoreClient() },
            afterSettle = {
                assertShows("Pair a machine to see the decisions its agents ask for.")
                assertShows("Pair a machine")
            },
        )
    }

    private fun renderLiveDecisionsWithItems(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "live-decisions-items",
            route = GoatRoute.Decisions,
            afterSettle = {
                assertShows("Decisions")
                assertShows("Decision inbox and history")
                assertShows("Ship the release?")
                assertShows("Go to thread")
            },
        )
    }

    /** N7-506: the Decisions entry row that lanes A2 and A10 mount (RN DecisionInboxRow.tsx). */
    private fun renderDecisionInboxEntryRow(outDir: File) {
        Wave12GN4RenderHarness.renderLightAndDark(
            outDir = outDir,
            stem = "decision-inbox-entry-row",
            afterSettle = { assertShows("decision") },
        ) {
            val client = PreviewGoatCoreClient()
            val navigator = Wave12GN4RenderHarness.workspaceNavigator(client)
            val content: @Composable () -> Unit = {
                si.goat.mobile.navigation.GoatNavigationHost(navigator = navigator) {
                    // Mounted the way a thread list group shows it: one card, the live entry first, then the
                    // "with agents" wording (RN DecisionInboxRow.tsx count == 0 branch).
                    androidx.compose.material3.Surface(
                        modifier = Modifier
                            .statusBarsPadding()
                            .padding(16.dp)
                            .fillMaxWidth(),
                        shape = androidx.compose.foundation.shape.RoundedCornerShape(12.dp),
                        color = si.goat.mobile.ui.theme.GoatTheme.colors.secondarySurface,
                    ) {
                        androidx.compose.foundation.layout.Column {
                            DecisionInboxEntry(coreClient = client)
                            si.goat.mobile.features.reviewdecisions.DecisionInboxRow(
                                summary = si.goat.mobile.core.DecisionInboxSummary(count = 0, total = 2),
                                onClick = {},
                            )
                        }
                    }
                }
            }
            content
        }
    }

    private fun renderLiveDecisionsEmpty(outDir: File) {
        Wave12GN4RenderHarness.renderRouteLightAndDark(
            outDir = outDir,
            stem = "live-decisions-empty",
            route = GoatRoute.Decisions,
            coreClientFactory = { EmptyLiveDecisionsCoreClient() },
            afterSettle = {
                assertShows("Decisions")
                assertShows("No pending thread requests")
            },
        )
    }
}

private class MultiEnvDecisionCoreClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    override suspend fun loadDecisionHistoryEnvironments(): CoreValueResult<List<DecisionEnvironment>> =
        CoreValueResult.Success(
            listOf(
                DecisionEnvironment("env-studio", "Mac Studio", connected = true),
                DecisionEnvironment("env-mini", "Mac mini", connected = true),
            ),
        )

    override suspend fun loadDecisionHistoryProjects(): CoreValueResult<List<DecisionProjectScope>> =
        CoreValueResult.Success(
            listOf(
                DecisionProjectScope("proj-goat", "goat", setOf("env-studio", "env-mini")),
                DecisionProjectScope("proj-docs", "docs", setOf("env-studio")),
            ),
        )
}

private class FailingDecisionHistoryCoreClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    override suspend fun loadDecisionHistory(query: DecisionHistoryQuery): CoreValueResult<DecisionHistoryPage> =
        CoreValueResult.Failure("Host connection timed out while fetching decisions.")
}

private class UnpairedDecisionCoreClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    override suspend fun loadDecisionHistoryEnvironments(): CoreValueResult<List<DecisionEnvironment>> =
        CoreValueResult.Success(emptyList())
}

private class EmptyLiveDecisionsCoreClient(
    private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
) : GoatCoreClient by base {
    private val emptyFlow: StateFlow<CoreValueResult<LiveDecisionInboxSnapshot>> =
        MutableStateFlow<CoreValueResult<LiveDecisionInboxSnapshot>>(
            CoreValueResult.Success(LiveDecisionInboxSnapshot(items = emptyList())),
        ).asStateFlow()

    override suspend fun loadLiveDecisionInbox(): CoreValueResult<LiveDecisionInboxSnapshot> =
        CoreValueResult.Success(LiveDecisionInboxSnapshot(items = emptyList()))

    override fun observeLiveDecisionInbox(): StateFlow<CoreValueResult<LiveDecisionInboxSnapshot>> =
        emptyFlow
}
