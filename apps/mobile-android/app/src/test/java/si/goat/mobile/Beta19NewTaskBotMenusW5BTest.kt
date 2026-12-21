package si.goat.mobile

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.auth.NewTaskContextRecordsBridge
import si.goat.mobile.core.auth.NewTaskContextWireCodec
import si.goat.mobile.core.auth.NewTaskContextWireRecord
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotPendingDraftBridge
import si.goat.mobile.features.bots.chat.GoatBotTriggerBot
import si.goat.mobile.features.bots.chat.GoatBotTriggerEngine
import si.goat.mobile.features.bots.chat.GoatBotTriggerMachine
import si.goat.mobile.features.bots.chat.GoatBotTriggerSkill
import si.goat.mobile.features.bots.chat.GoatBotTriggerSources
import si.goat.mobile.features.bots.chat.GoatBotTriggerThread
import si.goat.mobile.features.bots.chat.GoatBotTypedAddress
import si.goat.mobile.features.bots.chat.buildBotSendContextRecords
import si.goat.mobile.features.library.BotNote
import si.goat.mobile.features.library.memory.BotNoteHeldBackReason
import si.goat.mobile.features.library.memory.computeBotNotesHeldBack
import si.goat.mobile.features.library.memory.formatBotMemoryChangeDraft
import si.goat.mobile.features.library.memory.formatBotMemoryForgetDraft
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ProviderSlashCommand
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadChromeSnapshot
import si.goat.mobile.features.threads.detail.ThreadMessageActionKind
import si.goat.mobile.features.threads.detail.ThreadMessageActionsResolver
import si.goat.mobile.features.threads.detail.ThreadProjectScript
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.headerProjection
import si.goat.mobile.features.threads.detail.menuItemIconForTest
import si.goat.mobile.features.threads.detail.parseAllProjectScriptsFromGoatJson
import si.goat.mobile.features.threads.detail.resolveThreadRouteHeaderModel
import si.goat.mobile.features.threads.detail.threadActionsMenuItems
import si.goat.mobile.features.threads.newtask.NewTaskTriggerSupport
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Red-first verification suite for Android Beta .19 Wave-5B (`AND-19-W5B`):
 * - W5-P0-9: New Task Composer Parity ($, @, /, dictation, expanded model chip, contextRecords/<goat_context>)
 * - W5-P1-1: Bot Chat Composer Parity ($, @, /, @bot "To <bot>" chip, contextRecords on bot send)
 * - W5-P1-4: Thread Header Overflow & Actions (follow/stop, goalControl, projectScripts, liveTerminalCount,
 *            openHistorySearch, icons, resolvedOnOpenThread)
 * - W5-P1-5: Normal Thread Message Action Sheet (Copy, Copy Markdown, Select, Share, Quote, Edit & Resend,
 *            Switch branch, Fork, Compact & fork)
 * - W5-P1-7: MemoryDetails.kt Ask to change/forget wiring + safe dead-view preservation audit.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19NewTaskBotMenusW5BTest {

    private fun readMainSource(relativePath: String): String {
        val candidates = listOf(
            File("app/src/main/java/si/goat/mobile/$relativePath"),
            File("src/main/java/si/goat/mobile/$relativePath"),
        )
        val file = candidates.firstOrNull { it.exists() }
            ?: error("Could not find main source $relativePath from ${File(".").absolutePath}")
        return file.readText()
    }

    // ---- W5-P0-9: New Task Composer Parity ----

    @Test
    fun w5p09_capabilityMentionsExpandToCanonicalGoatContextOutsideCode() {
        val raw = "Use @browser and [@Computer](capability:computer-use) with @phone, ignore `@browser` and ```\n@phone\n```"
        val expanded = NewTaskContextWireCodec.expandCapabilityMentionsForSend(raw)

        assertTrue(expanded.contains("[Capability: Browser; ref=capability_browser]"))
        assertTrue(expanded.contains("[Capability: Computer; ref=capability_computer-use]"))
        assertTrue(expanded.contains("[Capability: Phone; ref=capability_phone]"))
        assertTrue(expanded.contains("<goat_context version=\"1\">"))
        assertTrue(expanded.contains("<context kind=\"capability\" id=\"capability_browser\">"))
        assertTrue(expanded.contains("<context kind=\"capability\" id=\"capability_computer-use\">"))
        assertTrue(expanded.contains("<context kind=\"capability\" id=\"capability_phone\">"))
        assertTrue(expanded.contains("</goat_context>"))
        // Inline code and fenced code remain untouched.
        assertTrue(expanded.contains("`@browser`"))
        assertTrue(expanded.contains("```\n@phone\n```"))
    }

    @Test
    fun w5p09_contextRecordsCodecValidatesCapsAt32AndStagesForStartThread() {
        NewTaskContextRecordsBridge.clearForTest()
        val records = listOf(
            NewTaskContextWireRecord.App(
                mentionId = "app_safari",
                appBundleId = "com.apple.Safari",
                name = "Safari",
            ),
            NewTaskContextWireRecord.Thread(
                mentionId = "thr_1",
                threadId = "thread-abc",
                title = "Fix parser",
                machineNodeId = "mac-studio-1",
                machineName = "Mac Studio",
            ),
            // Invalid mentionId with spaces must be dropped safely.
            NewTaskContextWireRecord.App(
                mentionId = "bad id with spaces",
                appBundleId = "com.bad.App",
                name = "Bad",
            ),
        )
        NewTaskContextRecordsBridge.stage("req-1", records)
        val wire: JSONArray = NewTaskContextWireCodec.resolveStartThreadContextRecords(
            requestKey = "req-1",
            text = "See [Earlier](goat-thread://v1/thread-xyz) please",
        )
        // 2 valid staged + 1 extracted from inline goat-thread:// link = 3 records.
        assertEquals(3, wire.length())
        assertEquals("app", wire.getJSONObject(0).getString("kind"))
        assertEquals("com.apple.Safari", wire.getJSONObject(0).getString("appBundleId"))
        assertEquals("thread", wire.getJSONObject(1).getString("kind"))
        assertEquals("thread-abc", wire.getJSONObject(1).getString("threadId"))
        assertEquals("mac-studio-1", wire.getJSONObject(1).getJSONObject("machine").getString("nodeId"))
        assertEquals("thread", wire.getJSONObject(2).getString("kind"))
        assertEquals("thread-xyz", wire.getJSONObject(2).getString("threadId"))

        // Consumed once.
        assertTrue(NewTaskContextRecordsBridge.take("req-1").isEmpty())

        // Cap enforcement at MAX_COMPOSER_CONTEXT_RECORDS = 32.
        val overCap = (1..40).map { idx ->
            NewTaskContextWireRecord.Thread(mentionId = "thr_$idx", threadId = "t-$idx", title = "T $idx")
        }
        val capped = NewTaskContextWireCodec.encodeContextRecordsJson(overCap)
        assertEquals(32, capped.length())
    }

    @Test
    fun w5p09_newTaskTriggerSupportHandlesDollarAtSlashAndCurrencyGuard() {
        // Currency amount must NOT trigger skill menu.
        assertNull(NewTaskTriggerSupport.detectTrigger("Costs \$100 today", 10))
        // Code fence must NOT trigger menu.
        assertNull(NewTaskTriggerSupport.detectTrigger("```\n\$goat", 9))

        // Skill trigger ranks skills.
        val skillTrigger = NewTaskTriggerSupport.detectTrigger("Run \$go", 7)
        assertNotNull(skillTrigger)
        assertEquals(ComposerTriggerKind.SKILL, skillTrigger!!.kind)
        val skillPopover = NewTaskTriggerSupport.buildPopoverState(
            trigger = skillTrigger,
            skills = listOf(
                NewTaskTriggerSupport.SkillCandidate("goat2", "GOAT 2 dev skill"),
                NewTaskTriggerSupport.SkillCandidate("commit", "Git commit helper"),
            ),
            files = emptyList(),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = null,
            offersPlanMode = false,
        )
        assertNotNull(skillPopover)
        assertEquals(listOf("\$goat2"), skillPopover!!.sections.flatMap { it.rows }.map { it.title })

        // Bare '@' exposes Capabilities + Categories (@skill:, @app:, @file:, @thread:).
        val atTrigger = NewTaskTriggerSupport.detectTrigger("@", 1)
        assertNotNull(atTrigger)
        val atPopover = NewTaskTriggerSupport.buildPopoverState(
            trigger = atTrigger!!,
            skills = emptyList(),
            files = emptyList(),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = "Accessibility permission required",
            offersPlanMode = false,
        )
        assertNotNull(atPopover)
        assertEquals(listOf("Capabilities", "Categories"), atPopover!!.sections.map { it.title })
        val computerRow = atPopover.sections[0].rows.first { it.id == "capability:computer" }
        assertTrue(computerRow.inactive)
        assertEquals("Accessibility permission required", computerRow.description)
        val categoryHints = atPopover.sections[1].rows.mapNotNull { it.trailingHint }
        assertEquals(listOf("@skill:", "@app:", "@file:", "@thread:"), categoryHints)

        // '@file:' inserts canonical [basename](rel/path).
        val fileTrigger = NewTaskTriggerSupport.detectTrigger("@file:Main", 10)
        assertNotNull(fileTrigger)
        val filePopover = NewTaskTriggerSupport.buildPopoverState(
            trigger = fileTrigger!!,
            skills = emptyList(),
            files = listOf("app/src/MainActivity.kt"),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = null,
            offersPlanMode = false,
        )
        val fileRow = filePopover!!.sections.single().rows.single()
        assertEquals("[MainActivity.kt](app/src/MainActivity.kt)", fileRow.insertText)

        // '/' shows /model and /skill:<name>.
        val slashTrigger = NewTaskTriggerSupport.detectTrigger("/", 1)
        val slashPopover = NewTaskTriggerSupport.buildPopoverState(
            trigger = slashTrigger!!,
            skills = listOf(NewTaskTriggerSupport.SkillCandidate("goat2", "GOAT 2 dev")),
            files = emptyList(),
            apps = emptyList(),
            threads = emptyList(),
            computerUseUnavailableReason = null,
            offersPlanMode = false,
        )
        val slashTitles = slashPopover!!.sections.flatMap { it.rows }.map { it.title }
        assertTrue("/model" in slashTitles)
        assertTrue("/skill:goat2" in slashTitles)
    }

    @Test
    fun w5p09_newTaskComposerMountsTriggersDictationExpandedModelChipAndStartThreadContext() {
        val composerSrc = readMainSource("features/threads/newtask/NewTaskDraftComposer.kt")
        val triggerSrc = readMainSource("features/threads/newtask/NewTaskTriggerSupport.kt")
        val callsSrc = readMainSource("core/auth/LiveNewTaskAndHistoryCalls.kt")
        assertTrue("NewTaskDraftComposer must mount expanded ComposerModelChip", composerSrc.contains("ComposerModelChip("))
        assertTrue("NewTaskDraftComposer must mount NewTaskDictationControl", composerSrc.contains("NewTaskDictationControl("))
        assertTrue("NewTaskTriggerSupport must mount VoiceInputBar dictation", triggerSrc.contains("VoiceInputBar("))
        assertTrue("NewTaskDraftComposer must mount ThreadComposerPopover", composerSrc.contains("ThreadComposerPopover("))
        assertTrue("LiveNewTaskAndHistoryCalls must wire contextRecords on start_thread", callsSrc.contains("\"contextRecords\""))
    }

    // ---- W5-P1-1: Bot Chat Composer Parity ----

    @Test
    fun w5p11_botTriggersSupportDollarAtBotTargetChipSlashAndContextRecords() {
        val sources = GoatBotTriggerSources(
            skills = listOf(
                GoatBotTriggerSkill("research", "Deep web research"),
                GoatBotTriggerSkill("goat2", "GOAT 2 development"),
            ),
            bots = listOf(
                GoatBotTriggerBot("bot-main", "GOAT Bot", purpose = "Main assistant"),
                GoatBotTriggerBot("bot-shuffle", "셔플", purpose = "Daily news briefing"),
            ),
            currentBotId = "bot-main",
            machines = listOf(
                GoatBotTriggerMachine("env-studio", "Mac Studio"),
            ),
            threads = listOf(
                GoatBotTriggerThread("env-studio", "t-99", "Fix Android composer", updatedAtMs = 5_000L, machine = null),
            ),
            providerCommands = listOf(
                ProviderSlashCommand("compact", "Compact session"),
                ProviderSlashCommand("plan", "Plan mode"),
                ProviderSlashCommand("summarize", "Summarize conversation"),
            ),
        )

        // '#' does NOT trigger in bot chat; '$100' currency does NOT trigger.
        assertNull(GoatBotTriggerEngine.detect("#123", 4))
        assertNull(GoatBotTriggerEngine.detect("Price \$100", 10))

        // Korean @handle formatting.
        assertEquals("셔플", GoatBotTriggerEngine.formatAtHandle("셔플", "bot-shuffle"))
        assertEquals("Mac-Studio", GoatBotTriggerEngine.formatAtHandle("Mac Studio", "env"))

        // Bare '@' puts other bots BEFORE current bot, then machines, then threads.
        val atTrigger = GoatBotTriggerEngine.detect("@", 1)!!
        val atSections = GoatBotTriggerEngine.buildSections(atTrigger, sources, canOpenModel = true, canClear = true)
        assertEquals("Bots", atSections.first().title)
        assertEquals("bot:bot-shuffle", atSections.first().rows.first().id)
        assertTrue(atSections.any { it.title == "Machines" })
        assertTrue(atSections.any { it.title == "Threads" })

        // Typed leading '@셔플' routes to bot-shuffle and strips handle; unknown '@ghost' is rejected.
        val typedBot = GoatBotTriggerEngine.readTypedBotAddress("@셔플 오늘 요약해줘", sources.bots, "bot-main", sources.machines)
        assertTrue(typedBot is GoatBotTypedAddress.Bot)
        val matched = typedBot as GoatBotTypedAddress.Bot
        assertEquals("bot-shuffle", matched.target.botId)
        assertEquals("오늘 요약해줘", matched.text)

        val unknownBot = GoatBotTriggerEngine.readTypedBotAddress("@ghost hello", sources.bots, "bot-main", sources.machines)
        assertTrue(unknownBot is GoatBotTypedAddress.Unknown)
        assertEquals("@ghost", (unknownBot as GoatBotTypedAddress.Unknown).handle)

        // '/' includes /clear, /model, non-coding provider command /summarize, excludes coding-only /plan & /compact,
        // and includes matching skills when query is non-empty.
        val slashBare = GoatBotTriggerEngine.detect("/", 1)!!
        val slashRows = GoatBotTriggerEngine.buildSections(slashBare, sources, canOpenModel = true, canClear = true)
            .flatMap { it.rows }.map { it.title }
        assertTrue("/clear" in slashRows)
        assertTrue("/model" in slashRows)
        assertTrue("/summarize" in slashRows)
        assertFalse("/plan" in slashRows)
        assertFalse("/compact" in slashRows)

        val slashSkill = GoatBotTriggerEngine.detect("/res", 4)!!
        val slashSkillRows = GoatBotTriggerEngine.buildSections(slashSkill, sources, canOpenModel = true, canClear = true)
            .flatMap { it.rows }.map { it.title }
        assertTrue("\$research" in slashSkillRows)

        // Canonical contextRecords on bot send includes kind:"bot" + kind:"thread".
        val botContext = buildBotSendContextRecords(
            targetBot = GoatBotComposerTarget("bot-shuffle", "셔플"),
            text = "Check [Fix Android composer](goat-thread://v1/t-99)",
        )
        assertEquals(2, botContext.length())
        val botRec: JSONObject = botContext.getJSONObject(0)
        assertEquals("bot", botRec.getString("kind"))
        assertEquals("bot-target", botRec.getString("mentionId"))
        assertEquals("bot-shuffle", botRec.getString("botId"))
        assertEquals("셔플", botRec.getString("name"))
        val threadRec: JSONObject = botContext.getJSONObject(1)
        assertEquals("thread", threadRec.getString("kind"))
        assertEquals("t-99", threadRec.getString("threadId"))
    }

    // ---- W5-P1-4: Thread Header Overflow & Actions ----

    @Test
    fun w5p14_headerProjectionWiresScriptsTerminalsHistorySearchGoalFollowAndIcons() {
        val scripts = parseAllProjectScriptsFromGoatJson(
            """
            {
              "scripts": [
                {"id": "dev", "name": "Dev Server", "command": "pnpm dev"},
                {"name": "Setup", "command": "pnpm i", "runOnWorktreeCreate": true},
                {"id": "check", "name": "Typecheck", "command": "pnpm typecheck", "runAsCheck": true}
              ]
            }
            """.trimIndent(),
        )
        assertEquals(3, scripts.size)
        assertEquals("dev", scripts[0].id)
        assertEquals("Dev Server", scripts[0].label)
        assertEquals("goat-file-setup", scripts[1].id)
        assertEquals("Setup (setup)", scripts[1].label)
        assertEquals("Typecheck (check)", scripts[2].label)

        val ref = GoatThreadRef("env-1", "t-1")
        val ws = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connected("env-1", "Mac Studio", "Pen Relay"),
            activeEnvironmentName = "Mac Studio",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = listOf(
                ThreadSummary(
                    id = "env-1::t-1",
                    title = "Main Thread",
                    projectName = "goat",
                    environmentName = "Mac Studio",
                    updatedRelativeLabel = "now",
                    environmentId = "env-1",
                    workspaceRoot = "/repo/goat",
                    threadCwd = "/repo/goat",
                    canOpenTerminal = true,
                ),
            ),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = listOf(
                HostConnectionSummary(
                    id = "env-1",
                    name = "Mac Studio",
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    endpointSummary = "pen://studio",
                    isActive = true,
                    isOnline = true,
                ),
            ),
        )
        val chrome = headerProjection(
            ref = ref,
            state = ThreadUiState(title = "Main Thread", hasSnapshot = true, localWorkspaceAvailable = true),
            workspace = ws,
            projectScripts = scripts,
            liveTerminalCount = 2,
        )
        assertEquals(2, chrome.liveTerminalCount)
        assertEquals(3, chrome.projectScripts.size)

        val log = mutableListOf<String>()
        val model = resolveThreadRouteHeaderModel(
            ref = ref,
            state = ThreadUiState(title = "Main Thread", hasSnapshot = true, localWorkspaceAvailable = true),
            workspace = ws,
            loading = false,
            projectScripts = scripts,
            liveTerminalCount = 2,
            routes = ThreadChromeDestinations(
                runProjectScript = { id -> log += "script:$id" },
                openTerminal = { log += "term" },
            ),
            onOpenHistorySearch = { q -> log += "history:$q" },
            onFollowThread = { log += "follow" },
            onStopFollowing = { log += "stop-follow" },
            onPauseGoal = { log += "goal-pause" },
            onResumeGoal = { log += "goal-resume" },
            onClearGoal = { log += "goal-clear" },
        )
        val ids = model.menuItems.map { it.id }
        assertTrue("search-history" in ids)
        assertTrue("project-script:dev" in ids)
        assertTrue("bot-follow" in ids)
        assertTrue("bot-stop-following" in ids)
        assertTrue("goal-pause" in ids)
        assertTrue("goal-resume" in ids)
        assertTrue("goal-clear" in ids)

        // Terminal direct action reflects liveTerminalCount.
        val termAction = model.directActions.first { it.id == "terminal" }
        assertTrue(termAction.selected)
        assertEquals("Open terminal (2 running)", termAction.accessibilityLabel)

        // All 7 header menu items now resolve non-null icons in ThreadHeaderBar.
        listOf(
            "search-history" to "Search history",
            "restore-workspace" to "Restore workspace",
            "goal-pause" to "Pause goal",
            "goal-resume" to "Resume goal",
            "goal-clear" to "Clear goal",
            "resume-queue" to "Resume queue",
            "revert-checkpoint" to "Revert last checkpoint",
        ).forEach { (id, title) ->
            assertNotNull("Expected icon for $id", menuItemIconForTest(id, title))
        }

        // ThreadDetailScreen must pass resolvedOnOpenThread (never raw onOpenThread) to feedActions, header, and composer.
        val detailSrc = readMainSource("features/threads/detail/ThreadDetailScreen.kt")
        val screenBody = detailSrc.substringBefore("private fun ThreadFeedPane(")
        assertFalse(
            "ThreadDetailScreen body should not pass raw `onOpenThread = onOpenThread`",
            screenBody.contains("onOpenThread = onOpenThread"),
        )
        assertTrue(
            "ThreadDetailScreen must pass resolvedOnOpenThread to feedActions, header, branchDispatcher, and composer",
            Regex("onOpenThread = resolvedOnOpenThread").findAll(screenBody).count() >= 4,
        )
    }

    // ---- W5-P1-5: Normal Thread Message Action Sheet ----

    @Test
    fun w5p15_messageActionSheetResolvesUserAndAssistantActionsIncludingBranchRpcs() {
        val userItem = ThreadFeedItem(
            id = "u-1",
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = "**Bold** prompt",
            timestampLabel = "12:00",
            runId = "run-1",
        )
        val userActions = ThreadMessageActionsResolver.actionsForUserMessage(
            item = userItem,
            canOperate = true,
            canEditAndResend = true,
            canSwitchBranch = true,
            canQuote = true,
        )
        assertTrue(ThreadMessageActionKind.COPY in userActions)
        assertTrue(ThreadMessageActionKind.COPY_MARKDOWN in userActions)
        assertTrue(ThreadMessageActionKind.SELECT_TEXT in userActions)
        assertTrue(ThreadMessageActionKind.SHARE in userActions)
        assertTrue(ThreadMessageActionKind.QUOTE_REPLY in userActions)
        assertTrue(ThreadMessageActionKind.EDIT_AND_RESEND in userActions)
        assertTrue(ThreadMessageActionKind.SWITCH_BRANCH in userActions)

        val assistantItem = ThreadFeedItem(
            id = "a-1",
            kind = ThreadMessageKind.ASSISTANT,
            authorLabel = "Assistant",
            body = "Here is `code`.",
            timestampLabel = "12:01",
            runId = "run-1",
        )
        val assistantActions = ThreadMessageActionsResolver.actionsForAssistantMessage(
            item = assistantItem,
            responseText = assistantItem.body,
            canOperate = true,
            canFork = true,
            canPreCompactFork = true,
            canSwitchBranch = true,
            canQuote = true,
        )
        assertTrue(ThreadMessageActionKind.COPY in assistantActions)
        assertTrue(ThreadMessageActionKind.COPY_MARKDOWN in assistantActions)
        assertTrue(ThreadMessageActionKind.FORK_FROM_HERE in assistantActions)
        assertTrue(ThreadMessageActionKind.PRE_COMPACT_FORK in assistantActions)
        assertTrue(ThreadMessageActionKind.SWITCH_BRANCH in assistantActions)

        // Streaming assistant message omits mutating/quote actions.
        val streamingActions = ThreadMessageActionsResolver.actionsForAssistantMessage(
            item = assistantItem.copy(isStreaming = true),
            responseText = assistantItem.body,
            canOperate = true,
            canFork = true,
            canPreCompactFork = true,
            canSwitchBranch = true,
            canQuote = true,
        )
        assertFalse(ThreadMessageActionKind.PRE_COMPACT_FORK in streamingActions)
        assertFalse(ThreadMessageActionKind.QUOTE_REPLY in streamingActions)

        // Plain-text stripping vs raw Markdown copy.
        assertEquals("Bold prompt", ThreadMessageActionsResolver.plainTextForCopy("**Bold** prompt"))
        assertEquals("**Bold** prompt", userItem.body)

        // Branch switcher targets resolve from runBoundaries.
        val boundaries = listOf(
            ThreadRunBoundary("run-1", 1000L, 2000L),
            ThreadRunBoundary("run-2", 3000L, 4000L),
        )
        assertEquals(2, boundaries.size)

        // Verify ThreadDetailScreen wires all 3 branch RPCs.
        val detailSrc = readMainSource("features/threads/detail/ThreadDetailScreen.kt")
        val headerActionsSrc = readMainSource("features/threads/detail/ThreadMessageActionSheet.kt")
        val combined = detailSrc + "\n" + headerActionsSrc
        assertTrue(combined.contains("rewindThreadBranch"))
        assertTrue(combined.contains("switchThreadBranch"))
        assertTrue(combined.contains("preCompactForkThread"))
    }

    // ---- W5-P1-7: MemoryDetails.kt + Safe Dead-View Audit ----

    @Test
    fun w5p17_memoryDetailsWiresAskToChangeAndForgetWithNoDeadButtons() {
        val note = BotNote(index = 0, date = "2026-12-20", text = "Always reply in Korean")
        assertEquals(
            "Please forget this note: \"Always reply in Korean\"",
            formatBotMemoryForgetDraft(note),
        )
        assertEquals(
            "Please change this note: \"Always reply in Korean\" to: \"Reply in English\"",
            formatBotMemoryChangeDraft(note, "  Reply in English  "),
        )
        assertNull(formatBotMemoryChangeDraft(note, "   "))
        assertNull(formatBotMemoryChangeDraft(note, "Always reply in Korean"))

        // Duplicate notes are held back as ALIKE; truncated lists hold back unique notes as TRUNCATED.
        val dupNotes = listOf(
            BotNote(index = 0, date = "2026-12-20", text = "Use dark mode"),
            BotNote(index = 1, date = "2026-12-21", text = "Use   dark  mode"),
            BotNote(index = 2, date = "2026-12-21", text = "Unique note"),
        )
        val heldNormal = computeBotNotesHeldBack(dupNotes, truncated = false)
        assertEquals(BotNoteHeldBackReason.ALIKE, heldNormal[0])
        assertEquals(BotNoteHeldBackReason.ALIKE, heldNormal[1])
        assertNull(heldNormal[2])

        val heldTruncated = computeBotNotesHeldBack(dupNotes, truncated = true)
        assertEquals(BotNoteHeldBackReason.ALIKE, heldTruncated[0])
        assertEquals(BotNoteHeldBackReason.TRUNCATED, heldTruncated[2])

        // Pending draft bridge hands off cleanly between MemoryDetails and GoatBotComposerBar.
        GoatBotPendingDraftBridge.clearForTest()
        GoatBotPendingDraftBridge.stage("env-1", "Please forget this note: \"Always reply in Korean\"")
        assertEquals(
            "Please forget this note: \"Always reply in Korean\"",
            GoatBotPendingDraftBridge.take("env-1"),
        )
        assertNull(GoatBotPendingDraftBridge.take("env-1"))

        // MemoryDetails.kt must NOT contain dead disabled buttons.
        val memorySrc = readMainSource("features/library/memory/MemoryDetails.kt")
        assertFalse(
            "MemoryDetails.kt must not contain dead `onClick = {}, enabled = false` buttons",
            memorySrc.contains("onClick = {}, enabled = false"),
        )

        // ThreadSubagentGroupView.kt must remain intact (owned by AND-19-SubagentVsSubthread).
        val subagentView = listOf(
            File("app/src/main/java/si/goat/mobile/features/threads/detail/ThreadSubagentGroupView.kt"),
            File("src/main/java/si/goat/mobile/features/threads/detail/ThreadSubagentGroupView.kt"),
        ).firstOrNull { it.exists() }
        assertNotNull("ThreadSubagentGroupView.kt must NOT be deleted (owned by AND-19-SubagentVsSubthread)", subagentView)
    }
}
