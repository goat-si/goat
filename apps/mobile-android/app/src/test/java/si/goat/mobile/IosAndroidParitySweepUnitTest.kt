package si.goat.mobile

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.PlaylistAdd
import androidx.compose.material.icons.rounded.SubdirectoryArrowLeft
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.MentionKind
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import si.goat.mobile.features.threads.agents.SlashCommandContext
import si.goat.mobile.features.threads.agents.TriggerCandidate
import si.goat.mobile.features.threads.detail.ActiveTriggerQuery
import si.goat.mobile.features.threads.detail.ComposerMentionPool
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.buildMentionPopoverState
import si.goat.mobile.features.threads.find.plainFindText
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadRowActionContext
import si.goat.mobile.features.threads.list.ThreadRowActionResolver

class IosAndroidParitySweepUnitTest {

    @Test
    fun stage2ModelPickerKeepsFavoritedLegacyModelsAndSearchesLegacyAndSortsFavoritesFirst() {
        val current = ComposerModelOption(
            id = "gpt-5.4",
            label = "GPT-5.4",
            provider = "Codex",
            providerInstanceId = "codex",
            providerDriver = "codex",
            efforts = listOf("High"),
            modes = listOf("Standard"),
        )
        val favModern = ComposerModelOption(
            id = "gpt-5.4-mini",
            label = "GPT-5.4 Mini",
            provider = "Codex",
            providerInstanceId = "codex",
            providerDriver = "codex",
            efforts = listOf("High"),
            modes = listOf("Standard"),
        )
        val favLegacy = ComposerModelOption(
            id = "gpt-4.1",
            label = "GPT-4.1 Legacy",
            provider = "Codex",
            providerInstanceId = "codex",
            providerDriver = "codex",
            efforts = listOf("High"),
            modes = listOf("Standard"),
            isLegacy = true,
        )
        val unstarredLegacy = ComposerModelOption(
            id = "o3-legacy",
            label = "o3 Legacy",
            provider = "Codex",
            providerInstanceId = "codex",
            providerDriver = "codex",
            efforts = listOf("High"),
            modes = listOf("Standard"),
            isLegacy = true,
        )
        val models = listOf(current, favModern, favLegacy, unstarredLegacy)
        val selection = ComposerSelection(modelId = "gpt-5.4", modelLabel = "GPT-5.4", providerInstanceId = "codex")

        val favoritesState = ModelPickerState.open(
            selection = selection,
            favoriteModelIds = setOf("codex::gpt-5.4-mini", "codex::gpt-4.1"),
        ).openModelList().selectTab(ModelPickerProviderTab.Favorites)
        val favIds = favoritesState.visibleModels(models).map { it.id }
        assertTrue("Favorited legacy model must stay visible in Favorites: $favIds", "gpt-4.1" in favIds)

        val searchState = ModelPickerState.open(selection = selection)
            .openModelList()
            .updateQuery("o3")
        val searchIds = searchState.visibleModels(models).map { it.id }
        assertTrue("Search must find legacy models: $searchIds", "o3-legacy" in searchIds)

        val providerState = ModelPickerState.open(
            selection = selection,
            favoriteModelIds = setOf("codex::gpt-5.4-mini"),
        ).openModelList()
        val providerIds = providerState.visibleModels(models).map { it.id }
        assertEquals("Favorited model must sort before non-favorited models: $providerIds", "gpt-5.4-mini", providerIds.first())
    }

    @Test
    fun runtimeModePickerOrderMatchesCanonicalIosOrder() {
        assertEquals(
            listOf(
                ComposerRuntimeMode.APPROVAL_REQUIRED,
                ComposerRuntimeMode.AUTO_ACCEPT_EDITS,
                ComposerRuntimeMode.AUTO,
                ComposerRuntimeMode.FULL_ACCESS,
            ),
            ComposerRuntimeMode.PICKER_ORDER,
        )
    }

    @Test
    fun koreanCapabilityAliasesMatchInMentionPopover() {
        fun capabilityIds(query: String): List<String> {
            val state = buildMentionPopoverState(
                trigger = ActiveTriggerQuery(SuggestionTrigger.MENTION, 0, query),
                pool = ComposerMentionPool(),
            )
            return state.sections.flatMap { it.rows }.map { it.id }
        }
        assertTrue("컴퓨터 must match computer", "capability:computer" in capabilityIds("컴퓨터"))
        assertTrue("브라우저 must match browser", "capability:browser" in capabilityIds("브라우저"))
        assertTrue("폰 must match phone", "capability:phone" in capabilityIds("폰"))
        assertTrue("휴대폰 must match phone", "capability:phone" in capabilityIds("휴대폰"))
    }

    @Test
    fun slashCommandsDeduplicateProviderCommandsAndExcludeVisibleSkills() {
        val sections = ComposerTriggerMenuLogic.slashCommands(
            query = "",
            context = SlashCommandContext(
                atMessageStart = true,
                offersBoard = false,
                offersSideChat = true,
                offersClear = true,
                offersFork = true,
                offersPlanMode = false,
                providerCommands = listOf(
                    ProviderSlashCommand("review", "First review"),
                    ProviderSlashCommand("REVIEW", "Duplicate review"),
                    ProviderSlashCommand("my-skill", "Collides with skill"),
                ),
            ),
            skills = listOf(
                TriggerCandidate(
                    id = "skill:my-skill",
                    kind = MentionKind.SKILL,
                    title = "my-skill",
                    description = "My skill",
                    insertText = "\$my-skill ",
                ),
            ),
        )
        val commandRows = sections.filter { it.label == "Commands" }.flatMap { it.rows }
        val names = commandRows.map { it.title.removePrefix("/").lowercase() }
        assertEquals("Provider commands must be deduplicated case-insensitively: $names", 1, names.count { it == "review" })
        assertFalse("Provider command colliding with visible skill must be excluded: $names", "my-skill" in names)
    }

    @Test
    fun remoteThreadContextMenuIncludesMarkUnreadAndFork() {
        val thread = ThreadSummary(
            id = "thr_remote",
            title = "Remote thread",
            projectName = "goat",
            environmentName = "lidge",
            updatedRelativeLabel = "1m",
            environmentId = "env_remote",
            isPinned = false,
            lastMessagePreview = "Done",
        )
        val entry = ThreadListV2Entry.ThreadRow(
            key = "env_remote::thr_remote",
            thread = thread,
            variant = ThreadListV2RowVariant.CARD,
            status = ThreadListStatus.READY,
            statusWord = null,
            workingDurationLabel = null,
            isPinned = false,
            isUnread = false,
            isSettled = false,
            isSnoozed = false,
            isWoke = false,
            snoozeWakeLabel = null,
            timeLabel = "1m",
            depth = 0,
            providerId = "codex",
            providerHistory = emptyList(),
            folderAndOriginLabel = "goat",
            hasProject = true,
            lastError = null,
            searchExcerpt = null,
            showWorktreeGlyph = false,
            prControl = null,
            machineLabel = "lidge",
            hasQueuedMessages = false,
            showTrailingDivider = true,
        )
        val metadata = ThreadListItemMetadata(
            threadId = "thr_remote",
            environmentId = "env_remote",
            isRemoteMachine = true,
            remoteMachineName = "lidge",
            remoteThreadCommandsSupported = true,
            canOperate = true,
            canMarkUnread = true,
            canFork = true,
        )
        val ctx = ThreadRowActionContext(
            entry = entry,
            metadata = metadata,
            availableCalls = ThreadListActionCall.entries.toSet(),
        )
        val actions = ThreadRowActionResolver.resolveMenu(ctx).flatMap { entryItem ->
            listOfNotNull(entryItem.action) + entryItem.children.mapNotNull { it.action }
        }
        assertTrue("Remote menu must include MarkUnread: $actions", ThreadRowAction.MarkUnread in actions)
        assertTrue(
            "Remote menu must include ForkCurrent or ForkNewWorktree: $actions",
            ThreadRowAction.ForkCurrent in actions || ThreadRowAction.ForkNewWorktree in actions,
        )
    }

    @Test
    fun plainFindTextStripsLinksLinearlyWithoutQuadraticBacktracking() {
        assertEquals("See docs and logo", plainFindText("See [docs](https://trygoat.ai) and ![logo](https://trygoat.ai/logo.png)"))
        val pathological = "![".repeat(10_000) + "tail"
        val startNs = System.nanoTime()
        val result = plainFindText(pathological)
        val elapsedMs = (System.nanoTime() - startNs) / 1_000_000L
        assertTrue(result.endsWith("tail"))
        assertTrue("Linear link strip took ${elapsedMs}ms (expected < 250ms)", elapsedMs < 250L)

        // Unmatched "[a](" repetitions must also stay O(N) without scanning to EOF repeatedly.
        val openParenFlood = "[a](".repeat(10_000) + "end"
        val start2Ns = System.nanoTime()
        val result2 = plainFindText(openParenFlood)
        val elapsed2Ms = (System.nanoTime() - start2Ns) / 1_000_000L
        assertTrue(result2.endsWith("end"))
        assertTrue("Linear link strip on [a]( flood took ${elapsed2Ms}ms (expected < 250ms)", elapsed2Ms < 250L)
    }

    @Test
    fun secretScannerRedactDetectedRemovesApiKeysAndPreservesSurroundingText() {
        val raw = "Use token ghp_1234567890abcdefghij1234567890 for deploy"
        assertTrue(si.goat.mobile.features.secrets.ComposerSecretScanner.detect(raw).isNotEmpty())
        val cleaned = si.goat.mobile.features.secrets.ComposerSecretScanner.redactDetected(raw)
        assertFalse("Secret must be stripped: $cleaned", cleaned.contains("ghp_"))
        assertTrue(cleaned.startsWith("Use token "))
        assertTrue(cleaned.endsWith(" for deploy"))
    }

    @Test
    fun composerSendVisualSwitchesIconAndLabelForSteerVsQueue() {
        val steer = si.goat.mobile.features.threads.detail.ComposerSendPresentation(
            label = "Steer",
            action = si.goat.mobile.features.threads.detail.ComposerDispatchMode.STEER,
            alternate = si.goat.mobile.features.threads.detail.ComposerDispatchMode.QUEUE,
            offersFollowUpChoice = true,
        )
        val queue = si.goat.mobile.features.threads.detail.ComposerSendPresentation(
            label = "Queue",
            action = si.goat.mobile.features.threads.detail.ComposerDispatchMode.QUEUE,
            alternate = si.goat.mobile.features.threads.detail.ComposerDispatchMode.STEER,
            offersFollowUpChoice = true,
        )
        val (steerIcon, steerLabel) = si.goat.mobile.features.threads.composer.resolveComposerSendVisual(steer, isOffline = false, sendBlockedReason = null, isKorean = false)
        val (queueIcon, queueLabel) = si.goat.mobile.features.threads.composer.resolveComposerSendVisual(queue, isOffline = false, sendBlockedReason = null, isKorean = false)
        assertEquals(Icons.Rounded.SubdirectoryArrowLeft, steerIcon)
        assertEquals(Icons.AutoMirrored.Rounded.PlaylistAdd, queueIcon)
        assertFalse("Steer and Queue accessibility labels must differ", steerLabel == queueLabel)
    }
}
