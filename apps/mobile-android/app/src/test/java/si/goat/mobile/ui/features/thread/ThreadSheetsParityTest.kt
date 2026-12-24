package si.goat.mobile.ui.features.thread

import androidx.compose.ui.graphics.Color
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentRowTone
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.ThreadAgentsPresentation
import si.goat.mobile.features.threads.agents.registerThreadAgentsDestination
import si.goat.mobile.features.liveview.remotebrowser.remoteBrowserStopFillColor
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.designsystem.theme.GoatTokens
import java.io.File
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.ThreadPendingRequestsState
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.canRespondToApproval
import si.goat.mobile.features.threads.detail.ComposerPlaceholder
import si.goat.mobile.features.threads.detail.composerPlaceholder
import si.goat.mobile.features.threads.detail.shortEffortStepLabel

/**
 * Focused W2C RN 1:1 parity tests across all six thread sheet/picker/card surfaces:
 * ThreadModelPicker, ThreadSettingsSheet, ThreadBrowserPreview, ThreadAgents,
 * HistorySearchSheet, and inline Pending Approval & Pending Question cards.
 */
class ThreadSheetsParityTest {

    private val replayModel = ComposerModelOption(
        id = "replay-dev",
        label = "Replay (dev)",
        provider = "Replay (dev)",
        efforts = emptyList(),
        modes = emptyList(),
    )

    private val codexDefault = ComposerModelOption(
        id = "gpt-6-luna",
        label = "GPT-6 Luna",
        provider = "Codex",
        efforts = listOf("Minimal", "Low", "Medium", "High", "Extra High"),
        modes = listOf("Standard", "Fast", "Ultrafast"),
        isDefault = true,
        defaultEffort = "High",
    )

    private val codexLegacy = ComposerModelOption(
        id = "gpt-5-legacy",
        label = "GPT-5 Legacy",
        provider = "Codex",
        efforts = listOf("Medium", "High"),
        modes = listOf("Standard"),
        isLegacy = true,
    )

    private val codexHidden = ComposerModelOption(
        id = "gpt-5-hidden",
        label = "GPT-5 Hidden",
        provider = "Codex",
        efforts = listOf("High"),
        modes = listOf("Standard"),
        isHidden = true,
    )

    // --- 1 & 2. ThreadModelPicker + ThreadSettingsSheet ---

    @Test
    fun modelPickerFiltersLegacyAndHiddenModelsAndSupportsManageHiddenToggle() {
        val catalog = listOf(replayModel, codexDefault, codexLegacy, codexHidden)
        val initial = ComposerSelection(
            modelId = replayModel.id,
            modelLabel = replayModel.label,
            effort = "Standard",
            mode = "Standard",
        )
        val codexTab = ModelPickerState.open(initial)
            .openModelList()
            .selectTab(ModelPickerProviderTab.Provider("Codex"))

        assertTrue(codexTab.hasLegacyModels(catalog))
        assertFalse(codexTab.hasActiveFilters())
        assertEquals(
            "Default view hides legacy and hidden models",
            listOf(codexDefault.id),
            codexTab.visibleModels(catalog).map { it.id },
        )
        assertEquals("Search Codex models", codexTab.searchPlaceholder(catalog))

        val withLegacy = codexTab.toggleShowLegacy()
        assertTrue(withLegacy.hasActiveFilters())
        assertEquals(
            listOf(codexDefault.id, codexLegacy.id),
            withLegacy.visibleModels(catalog).map { it.id },
        )

        val managingHidden = codexTab.toggleManageHidden()
        assertEquals(
            "Manage hidden models reveals both legacy and hidden entries",
            listOf(codexDefault.id, codexLegacy.id, codexHidden.id),
            managingHidden.visibleModels(catalog).map { it.id },
        )

        // Hiding a visible model removes it once manageHidden turns off.
        val toggledHide = managingHidden.toggleHidden(codexDefault).toggleManageHidden()
        assertTrue(toggledHide.visibleModels(catalog).isEmpty())
        assertEquals("No available models", toggledHide.emptyStateText(catalog))

        // P1-3 regression: catalog-hidden model (option.isHidden == true) can be unhidden!
        val unhiddenCatalogModel = managingHidden.toggleHidden(codexHidden).toggleManageHidden()
        assertFalse(unhiddenCatalogModel.isHidden(codexHidden))
        assertEquals(
            listOf(codexDefault.id, codexHidden.id),
            unhiddenCatalogModel.visibleModels(catalog).map { it.id },
        )
        // Re-hiding restores hidden state.
        val rehidden = unhiddenCatalogModel.toggleManageHidden().toggleHidden(codexHidden).toggleManageHidden()
        assertTrue(rehidden.isHidden(codexHidden))
        assertEquals(listOf(codexDefault.id), rehidden.visibleModels(catalog).map { it.id })
    }

    @Test
    fun settingsSheetEffortTitleZeroReasoningCaptionShortLabelsAndRuntimeModeMatchRn() {
        val replaySel = ComposerSelection(
            modelId = replayModel.id,
            modelLabel = replayModel.label,
            effort = "",
            mode = "",
        )
        val state = ModelPickerState.open(replaySel)
        assertEquals("Standard", state.effortTitle(replayModel))
        assertEquals(
            "Replay (dev) has no reasoning levels to choose from.",
            state.noReasoningCaption(replayModel),
        )
        assertFalse(state.isDefaultEffort(replayModel))
        assertEquals("Full access", state.draft.runtimeMode)

        val supervised = state.chooseRuntimeMode("Supervised")
        assertEquals("Supervised", supervised.committedSelection()?.runtimeMode)

        val codexState = state.chooseModel(codexDefault)
        assertEquals("High", codexState.effortTitle(codexDefault))
        assertTrue(codexState.isDefaultEffort(codexDefault))
        assertEquals("Med", shortEffortStepLabel("Medium", 5))
        assertEquals("Extra", shortEffortStepLabel("Extra High", 5))
        assertEquals("Min", shortEffortStepLabel("Minimal", 5))
        assertEquals("Medium", shortEffortStepLabel("Medium", 3))
    }

    @Test
    fun modelPickerSourceIncludesFilterMenuAndPinnedFooterParity() {
        val sheets = readMainSource("features/threads/detail/ThreadComposerSheets.kt")
        assertTrue(sheets.contains("\"Model & reasoning\""))
        assertTrue(sheets.contains("\"Model filters\""))
        assertTrue(sheets.contains("\"Manage hidden models\""))
        assertTrue(sheets.contains("\"Show legacy models\""))
        assertTrue(sheets.contains("has no reasoning levels to choose from."))
        assertTrue(sheets.contains("PickerSettingsFooter("))
        assertTrue(sheets.contains("PICKER_RUNTIME_MODES"))
    }

    // --- 3. ThreadBrowserPreview ---

    @Test
    fun remoteBrowserStopButtonContrastAndFullBleedDockMatchRn() {
        listOf(false, true).forEach { isDark ->
            val fill = remoteBrowserStopFillColor(isDark)
            val ratio = contrast(Color.White, fill)
            assertTrue(
                "Stop browser control white-on-crimson contrast (${"%.2f".format(ratio)}:1) must be >= 4.5:1",
                ratio >= 4.5,
            )
        }
        val source = readMainSource("features/liveview/remotebrowser/RemoteBrowserScreen.kt")
        assertFalse("the icon of an empty view is always muted", source.contains("colors.focus"))
        assertTrue(source.contains("remoteBrowserStopFillColor("))
        assertTrue(source.contains("HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)"))
    }

    // --- 4. ThreadAgents ---

    @Test
    fun threadAgentsPresentationMatchesRnRowCopyTonesAndDurations() {
        val finished = SubagentEntry(
            id = "sa-1",
            label = "Inspect the demo",
            runId = "run-1",
            status = SubagentStatus.COMPLETED,
            startedAtMs = 1_000L,
            updatedAtMs = 1_005L,
            completedAtMs = 1_005L,
            providerName = "Codex",
            modelLabel = "6 Luna",
            memoryLimitLabel = "none",
            detail = "Inspection complete.",
            childThreadId = "child-1",
        )
        val presented = ThreadAgentsPresentation.present(finished, nowMs = 5_000L)
        assertEquals("Inspect the demo", presented.title)
        assertEquals("Completed", presented.statusLabel)
        assertEquals(SubagentRowTone.COMPLETED, presented.tone)
        assertEquals("5ms", presented.elapsedLabel)
        assertEquals("Codex · 6 Luna", presented.metadataLine)
        assertEquals("Memory limit: none", presented.memoryLimitLine)
        assertEquals("Inspection complete.", presented.detail)
        assertTrue(presented.canOpenThread)

        val working = finished.copy(
            id = "sa-2",
            status = SubagentStatus.RUNNING,
            completedAtMs = null,
            remoteHost = "mac-studio",
        )
        val workingPresented = ThreadAgentsPresentation.present(working, nowMs = 136_000L)
        assertEquals("Working", workingPresented.statusLabel)
        assertEquals(SubagentRowTone.WORKING, workingPresented.tone)
        assertEquals("2m 15s", workingPresented.elapsedLabel)
        assertFalse("Remote subagent without resolved host is not locally openable", workingPresented.canOpenThread)

        assertEquals(SubagentRowTone.FAILED, ThreadAgentsPresentation.toneFor(SubagentStatus.FAILED))
        assertEquals("Failed", ThreadAgentsPresentation.statusLabel(SubagentStatus.FAILED))
        assertEquals(SubagentRowTone.STOPPED, ThreadAgentsPresentation.toneFor(SubagentStatus.CANCELLED))
        assertEquals("Cancelled", ThreadAgentsPresentation.statusLabel(SubagentStatus.CANCELLED))
        assertEquals("12ms", ThreadAgentsPresentation.formatDuration(12L))
        assertEquals("42s", ThreadAgentsPresentation.formatDuration(42_000L))
        assertEquals("1h 2m", ThreadAgentsPresentation.formatDuration(3_720_000L))
        assertNull(ThreadAgentsPresentation.formatDuration(0L))
        assertNull(ThreadAgentsPresentation.formatDuration(null))

        val registry = GoatDestinationRegistry()
        registry.registerThreadAgentsDestination(subagentsFor = { MutableStateFlow(listOf(finished)) })
        assertTrue(registry.isRegistered(GoatRouteName.ThreadAgents))
    }

    // --- 5. HistorySearchSheet ---

    @Test
    fun historySearchSheetMatchesRnCleanInputAndMaxLengthCap() {
        val source = readMainSource("features/threads/find/HistorySearchSheet.kt")
        assertTrue(source.contains("dragHandle = null"))
        assertTrue(source.contains("HISTORY_SEARCH_QUERY_MAX_LENGTH"))
        assertFalse("RN HistorySearchSheet input has no leading search icon", source.contains("Icons.Rounded.Search"))
    }

    // --- 6. Inline Pending Approval & Pending Question Cards ---

    @Test
    fun pendingApprovalStyleLabelsAndComposerDeclinePlaceholderMatchRn() {
        val defaultApproval = PendingApproval(
            requestId = "appr-1",
            kind = ProviderRequestKind.PERMISSION,
            detail = "check demo\ncwd /workspace/goat-mobile-demo",
        )
        val presentation = resolveApprovalPresentation(defaultApproval)
        assertEquals("Approval needed", presentation.badge)
        assertEquals("App permission", presentation.title)
        assertEquals(
            listOf("Allow once", "Allow session", "Decline"),
            presentation.options.map { it.label },
        )
        assertEquals(
            listOf(
                ProviderApprovalDecision.ACCEPT,
                ProviderApprovalDecision.ACCEPT_FOR_SESSION,
                ProviderApprovalDecision.DECLINE,
            ),
            presentation.options.map { it.decision },
        )

        // Single-call approvals omit Allow session; response eligibility fails closed when stale, closed, or non-live.
        val singleCallPresentation = resolveApprovalPresentation(
            defaultApproval.copy(detail = "Allow this exact single call only"),
        )
        assertEquals(listOf("Allow once", "Decline"), singleCallPresentation.options.map { it.label })
        assertFalse(canRespondToApproval(defaultApproval, canOperate = false, responding = false, closed = false, pendingIds = setOf("appr-1")))
        assertFalse(canRespondToApproval(defaultApproval, canOperate = true, responding = true, closed = false, pendingIds = setOf("appr-1")))
        assertFalse(canRespondToApproval(defaultApproval, canOperate = true, responding = false, closed = true, pendingIds = setOf("appr-1")))
        assertFalse(canRespondToApproval(defaultApproval, canOperate = true, responding = false, closed = false, pendingIds = emptySet()))
        assertFalse(
            canRespondToApproval(
                defaultApproval.copy(responseCapability = RequestResponseCapability.NOT_RESUMABLE),
                canOperate = true,
                responding = false,
                closed = false,
                pendingIds = setOf("appr-1"),
            ),
        )
        assertTrue(canRespondToApproval(defaultApproval, canOperate = true, responding = false, closed = false, pendingIds = setOf("appr-1")))

        val pendingApprovalItem = ThreadFeedItem(
            id = "m-appr",
            kind = ThreadMessageKind.APPROVAL,
            authorLabel = "Agent",
            body = "",
            timestampLabel = "10:05 AM",
            approval = InlineApprovalPayload(
                approvalId = "appr-1",
                title = "App permission",
                command = "check demo\ncwd /workspace/goat-mobile-demo",
                riskLabel = "",
                decisionState = InlineDecisionState.PENDING,
            ),
        )
        val pendingState = ThreadUiState(
            threadId = "t1",
            hasSnapshot = true,
            items = listOf(pendingApprovalItem),
        )
        assertEquals(ComposerPlaceholder.DECLINE_WITH_FEEDBACK, composerPlaceholder(pendingState))

        val approvedState = pendingState.copy(
            items = listOf(
                pendingApprovalItem.copy(
                    approval = pendingApprovalItem.approval!!.copy(decisionState = InlineDecisionState.APPROVED),
                ),
            ),
        )
        assertEquals(ComposerPlaceholder.ASK_ANYTHING, composerPlaceholder(approvedState))
        assertEquals(
            ComposerPlaceholder.DECLINE_WITH_FEEDBACK,
            composerPlaceholder(approvedState.copy(hasPendingApproval = true)),
        )
        assertEquals(
            ComposerPlaceholder.DECLINE_WITH_FEEDBACK,
            composerPlaceholder(approvedState, hasPendingApproval = true),
        )
        assertEquals(ComposerPlaceholder.ASK_ANYTHING, composerPlaceholder(approvedState.copy(isOffline = true)))
        assertEquals(ComposerPlaceholder.CONNECT_HOST, composerPlaceholder(approvedState.copy(hasSnapshot = false)))
    }

    @Test
    fun pendingQuestionSubmissionResolutionAndCardCopyMatchRn() {
        val options = listOf(UserInputOption("Compact"), UserInputOption("Comfortable"))
        val singleQuestion = UserInputQuestion(
            id = "q1",
            header = "Density",
            question = "Choose a layout density",
            options = options,
            multiSelect = false,
            allowCustomAnswer = true,
        )
        val singleRequest = PendingUserInput(requestId = "req-1", questions = listOf(singleQuestion))
        val state = ThreadPendingRequestsState()
        state.changeUserInputCustomAnswer("req-1", "q1", "   ")
        assertNull(state.answersOrNull(singleRequest))

        state.selectUserInputOption("req-1", singleQuestion, "Compact")
        assertEquals(mapOf("q1" to listOf("Compact")), state.answersOrNull(singleRequest))

        state.changeUserInputCustomAnswer("req-1", "q1", "  Custom layout  ")
        assertEquals(mapOf("q1" to listOf("Custom layout")), state.answersOrNull(singleRequest))

        val attachmentOnlyState = ThreadPendingRequestsState()
        val attachment = ComposerAttachment("att-1", "spec.txt", AttachmentKind.FILE, "4 B", "content://spec", "text/plain", 4)
        assertEquals(0, attachmentOnlyState.addAttachments(singleRequest, "q1", listOf(attachment)))
        assertEquals(mapOf("q1" to emptyList<String>()), attachmentOnlyState.answersOrNull(singleRequest))

        // Single-select replaces; multi-select preserves multiple choices and toggles cleanly.
        val singleSelectState = ThreadPendingRequestsState()
        singleSelectState.selectUserInputOption("req-1", singleQuestion, "Compact")
        assertEquals(listOf("Compact"), singleSelectState.selectedValues("req-1", "q1"))
        singleSelectState.selectUserInputOption("req-1", singleQuestion, "Comfortable")
        assertEquals(listOf("Comfortable"), singleSelectState.selectedValues("req-1", "q1"))

        val multiQuestion = singleQuestion.copy(id = "q2", multiSelect = true)
        val multiRequest = PendingUserInput(requestId = "req-2", questions = listOf(multiQuestion))
        val multiState = ThreadPendingRequestsState()
        multiState.selectUserInputOption("req-2", multiQuestion, "Compact")
        multiState.selectUserInputOption("req-2", multiQuestion, "Comfortable")
        assertEquals(listOf("Compact", "Comfortable"), multiState.selectedValues("req-2", "q2"))
        assertEquals(mapOf("q2" to listOf("Compact", "Comfortable")), multiState.answersOrNull(multiRequest))
        multiState.selectUserInputOption("req-2", multiQuestion, "Compact")
        assertEquals(listOf("Comfortable"), multiState.selectedValues("req-2", "q2"))

        val approvalPresentation = readMainSource("features/threads/ThreadApprovalPresentation.kt")
        val questionCard = readMainSource("features/threads/detail/ThreadPendingQuestionCard.kt")
        assertTrue(approvalPresentation.contains("\"Allow session\""))
        assertTrue(approvalPresentation.contains("\"Decline\""))
        assertTrue(questionCard.contains("R.string.b23t_input_needed"))
        assertTrue(questionCard.contains("R.string.b23t_input_title"))
        assertTrue(questionCard.contains("R.string.b23t_input_custom"))
        assertTrue(questionCard.contains("R.string.b23t_input_submit"))
        assertTrue(questionCard.contains("if (collapsed)"))
        assertTrue(questionCard.contains("StopPill("))
        assertTrue(questionCard.contains(".selectable("))
        assertTrue(questionCard.contains(".toggleable("))
    }

    private fun channel(value: Float): Double {
        val c = value.toDouble()
        return if (c <= 0.04045) c / 12.92 else ((c + 0.055) / 1.055).pow(2.4)
    }

    private fun luminance(color: Color): Double =
        0.2126 * channel(color.red) + 0.7152 * channel(color.green) + 0.0722 * channel(color.blue)

    private fun contrast(a: Color, b: Color): Double {
        val la = luminance(a)
        val lb = luminance(b)
        return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
    }

    private fun readMainSource(relative: String): String {
        val path = "src/main/java/si/goat/mobile/$relative"
        val file = listOf(File(path), File("app/$path"), File("apps/mobile-android/app/$path"))
            .firstOrNull { it.isFile }
            ?: error("Missing main source $relative")
        return file.readText()
    }
}
