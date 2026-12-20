package si.goat.mobile.ui.features.thread

import androidx.compose.ui.graphics.Color
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.ComposerModelOption
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.features.agentawareness.SubagentEntry
import si.goat.mobile.features.agentawareness.SubagentRowTone
import si.goat.mobile.features.agentawareness.SubagentStatus
import si.goat.mobile.features.agentawareness.ThreadAgentsPresentation
import si.goat.mobile.features.agentawareness.registerThreadAgentsDestination
import si.goat.mobile.features.remotebrowser.remoteBrowserStopFillColor
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.theme.GoatTokens
import java.io.File
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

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
        val sheets = readMainSource("ui/features/thread/ThreadComposerSheets.kt")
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
        val source = readMainSource("features/remotebrowser/RemoteBrowserScreen.kt")
        assertTrue(source.contains("unavailableIconTint("))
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
        val source = readMainSource("features/conversationfind/HistorySearchSheet.kt")
        assertTrue(source.contains("dragHandle = null"))
        assertTrue(source.contains("HISTORY_SEARCH_QUERY_MAX_LENGTH"))
        assertFalse("RN HistorySearchSheet input has no leading search icon", source.contains("Icons.Rounded.Search"))
    }

    // --- 6. Inline Pending Approval & Pending Question Cards ---

    @Test
    fun pendingApprovalStyleLabelsAndComposerDeclinePlaceholderMatchRn() {
        val pendingStyle = approvalDecisionVisualStyle(InlineDecisionState.PENDING, GoatTokens.LightColors)
        assertEquals("Approval needed", pendingStyle.label)
        assertEquals("Allow once", approvalPrimaryLabel(requiresBiometric = false))
        assertEquals("Verify & Allow", approvalPrimaryLabel(requiresBiometric = true))

        // P1-1 regression: Allow session is fail-closed under biometric protection and requires a real handler.
        assertFalse(showsAllowSessionButton(allowsSessionApproval = true, requiresBiometric = true, hasAllowSessionHandler = true))
        assertFalse(showsAllowSessionButton(allowsSessionApproval = true, requiresBiometric = false, hasAllowSessionHandler = false))
        assertFalse(showsAllowSessionButton(allowsSessionApproval = false, requiresBiometric = false, hasAllowSessionHandler = true))
        assertTrue(showsAllowSessionButton(allowsSessionApproval = true, requiresBiometric = false, hasAllowSessionHandler = true))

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
        assertEquals("Decline with feedback", composerPlaceholderText(pendingState))

        val approvedState = pendingState.copy(
            items = listOf(
                pendingApprovalItem.copy(
                    approval = pendingApprovalItem.approval!!.copy(decisionState = InlineDecisionState.APPROVED),
                ),
            ),
        )
        assertEquals("Message GOAT 2 (@mention, /slash)", composerPlaceholderText(approvedState))
    }

    @Test
    fun pendingQuestionSubmissionResolutionAndCardCopyMatchRn() {
        assertNull(resolvePendingAskSubmission(selectedOptions = emptyList(), draftAnswer = "   ", hasAttachments = false))
        assertEquals("Compact", resolvePendingAskSubmission(selectedOptions = listOf("Compact"), draftAnswer = "", hasAttachments = false))
        assertEquals(
            "Compact, Custom layout",
            resolvePendingAskSubmission(selectedOptions = listOf("Compact"), draftAnswer = "  Custom layout  ", hasAttachments = false),
        )
        assertEquals("", resolvePendingAskSubmission(selectedOptions = emptyList(), draftAnswer = "", hasAttachments = true))

        // P1-2 regression: single-select replaces; multi-select preserves multiple choices and toggles cleanly.
        assertEquals(listOf("Compact"), toggleAskOptionSelection(emptyList(), "Compact", multiSelect = false))
        assertEquals(listOf("Comfortable"), toggleAskOptionSelection(listOf("Compact"), "Comfortable", multiSelect = false))
        assertEquals(emptyList<String>(), toggleAskOptionSelection(listOf("Comfortable"), "Comfortable", multiSelect = false))

        val multi1 = toggleAskOptionSelection(emptyList(), "Compact", multiSelect = true)
        val multi2 = toggleAskOptionSelection(multi1, "Comfortable", multiSelect = true)
        assertEquals(listOf("Compact", "Comfortable"), multi2)
        assertEquals("Compact, Comfortable", resolvePendingAskSubmission(multi2, "", hasAttachments = false))
        val multi3 = toggleAskOptionSelection(multi2, "Compact", multiSelect = true)
        assertEquals(listOf("Comfortable"), multi3)

        val cards = readMainSource("ui/features/thread/ThreadInteractiveCards.kt")
        assertTrue(cards.contains("\"Allow session\""))
        assertTrue(cards.contains("\"Decline\""))
        assertTrue(cards.contains("\"User input needed\""))
        assertTrue(cards.contains("\"Fill in the pending answers\""))
        assertTrue(cards.contains("\"Or type a custom answer\""))
        assertTrue(cards.contains("\"Submit answers\""))
        assertTrue(cards.contains("CollapsedAskBar("))
        assertTrue(cards.contains("PendingCardStopButton("))
        assertTrue(cards.contains(".selectableGroup()"))
        assertTrue(cards.contains(".toggleable("))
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
