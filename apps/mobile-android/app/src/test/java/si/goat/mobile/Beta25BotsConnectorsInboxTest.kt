package si.goat.mobile

import androidx.compose.foundation.layout.Column
import si.goat.mobile.features.bots.tab.BotsInlineSearchRow
import si.goat.mobile.features.bots.tab.BotsTabHeaderTrailing
import si.goat.mobile.features.bots.tab.botsSearchToggle
import android.graphics.Bitmap
import android.net.Uri
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.material3.Text
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.AnnotatedString
import java.io.File
import java.time.Duration
import java.util.Locale
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalOptions
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotEmptyState
import si.goat.mobile.features.bots.chat.GoatBotEmptyStateResolver
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotQueueCalls
import si.goat.mobile.features.bots.chat.GoatBotTaskSummaryFold
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.chat.GoatBotUserText
import si.goat.mobile.features.bots.chat.GoatBotWorkKind
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.canReturnToComposer
import si.goat.mobile.features.bots.chat.goatBotQueueCalls
import si.goat.mobile.features.bots.chat.goatBotRichContentScope
import si.goat.mobile.features.bots.chat.resolveGoatBotAttachmentFromUri
import si.goat.mobile.features.bots.editor.MemberBotEditorSheet
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.bots.proactive.BotBriefingHiddenItems
import si.goat.mobile.features.bots.tab.BotsScreen
import si.goat.mobile.features.bots.tab.BotsTabState
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxScreen
import si.goat.mobile.features.inbox.inboxFocusApprovalOptions
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.markdown.ForgeLinks
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.RustPreferencesStoreAdapter
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.SettingsGoatBotPrefs
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.bot.BotProfileEditorSheet
import si.goat.mobile.features.settings.bot.ConnectorOAuthOutcome
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns
import si.goat.mobile.features.settings.bot.parseConnectorOAuthReturn
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailScreen
import si.goat.mobile.features.settings.mainBotDraftImpl
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.features.settings.saveMainBotImpl
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.list.ThreadListSettingsStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.GoatWorkspaceApp
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.bots.chat.GoatBotOnScreenTracker

/** Beta .25 lane A6: bots, connectors and Inbox, driven through the real services and pages against a fake computer. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h5000dp")
class Beta25BotsConnectorsInboxTest {
    private val originalLocale = Locale.getDefault()
    private var openUi: Ui? = null

    @Before
    fun setUp() {
        Locale.setDefault(Locale.US)
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        RuntimeEnvironment.getApplication().getSharedPreferences("goat2_settings_local_prefs", 0).edit().clear().commit()
    }

    @After
    fun tearDown() {
        openUi?.close()
        BotBriefingHiddenItems.resetForTests()
        ServerQueueAndHoldStore.clearAllForTests()
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = null
        BotHostStatusStore.clear(ENV)
        LiveSettingsSuiteRuntimeBindings.liveViewHttp = null
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
        Locale.setDefault(originalLocale)
    }

    // ---- D2-NEW-03: the permission mode in the bot chat's model picker ----

    @Test
    fun d2new03_thePickerStartsAtTheModeTheBotReallyUses() = runTest {
        val live = attachLive()
        live.emitBot { put("runtimeMode", "approval-required") }
        assertEquals("Supervised", opened(live.chat()).selectedModel?.runtimeMode)
    }

    @Test
    fun d2new03_aStricterModeIsSentAndShown() = runTest {
        val live = attachLive()
        live.emitBot { put("runtimeMode", "full-access") }
        val chat = live.chat()
        val shown = opened(chat).selectedModel!!
        val result = chat.selectModel(shown.copy(runtimeMode = "Supervised"))
        assertTrue("$result", result is M4CResult.Success)
        assertEquals("approval-required", live.sent("update_bot").single().optString("runtimeMode"))
        assertEquals("Supervised", (result as M4CResult.Success).value.selectedModel?.runtimeMode)
    }

    @Test
    fun d2new03_changingOnlyTheModelNeverTouchesTheMode() = runTest {
        val live = attachLive()
        live.emitBot { put("runtimeMode", "approval-required") }
        val chat = live.chat()
        val shown = opened(chat).selectedModel!!
        chat.selectModel(shown.copy(modelId = "claude-sonnet", modelLabel = "claude-sonnet"))
        val sent = live.sent("update_bot").single()
        assertFalse("An unchanged mode is not written: $sent", sent.has("runtimeMode"))
        assertEquals("Supervised", opened(chat).selectedModel?.runtimeMode)
    }

    @Test
    fun d2new03_aSecondChatChangesItsOwnThreadOnly() = runTest {
        val live = attachLive()
        live.emitBot {
            put("runtimeMode", "full-access")
            put("chatTabs", JSONArray().put(JSONObject().put("threadId", "thr-second")))
        }
        val chat = live.chat()
        opened(chat)
        val second = (chat.selectChatTab("thr-second", "thr-second") as M4CResult.Success).value
        chat.selectModel(second.selectedModel!!.copy(runtimeMode = "Auto-accept edits"))
        val sent = live.sent("change_thread").single()
        assertEquals("thr-second", sent.optString("threadId"))
        assertEquals("auto-accept-edits", sent.optString("runtimeMode"))
        assertTrue("The bot's own mode stays", live.sent("update_bot").isEmpty())
    }

    // ---- D2-NEW-04 and D2-NEW-23: backup models and separate memory come from the computer ----

    @Test
    fun d2new04_theBackupModelsChosenOnTheComputerAreShown() = runTest {
        val live = attachLive()
        live.emitBot { put("approvedFallbacks", desktopBackups()) }
        assertEquals(listOf("claude-sonnet", "gpt-5", "gemini-pro"), live.load().goatBot.backupModels.map { it.model })
    }

    @Test
    fun d2new04_addingOneKeepsTheListWithItsOptionsAndConsent() = runTest {
        val live = attachLive()
        val before = desktopBackups()
        live.emitBot { put("approvedFallbacks", before) }
        live.load()
        val result = live.service.apply(SettingsMutation.AddBackupModel("claude:claude-haiku", "claude-haiku", "claude"))
        assertTrue("$result", result is M4CResult.Success)
        val sent = live.sent("update_bot").single().getJSONArray("approvedFallbacks")
        assertEquals("Three from the computer and the new one: $sent", 4, sent.length())
        for (i in 0 until 3) assertTrue("Entry $i must survive: ${sent.getJSONObject(i)}", before.getJSONObject(i).similarTo(sent.getJSONObject(i)))
        assertEquals("claude-haiku", sent.getJSONObject(3).getJSONObject("selection").getString("model"))
    }

    @Test
    fun d2new04_aFourthModelFits() = runTest {
        val live = attachLive()
        live.emitBot { put("approvedFallbacks", desktopBackups()) }
        live.load()
        val ui = renderPage(live, SettingsRoute.GOAT_BOT)
        ui.scrollTo("Add a backup model")
        assertFalse("${ui.texts()}", ui.has("Up to 3"))
    }

    @Test
    fun d2new04_removingOneKeepsTheOthersAsTheyWere() = runTest {
        val live = attachLive()
        val before = desktopBackups()
        live.emitBot { put("approvedFallbacks", before) }
        live.load()
        live.service.apply(SettingsMutation.RemoveBackupModel("claude:claude-sonnet"))
        val sent = live.sent("update_bot").single().getJSONArray("approvedFallbacks")
        assertEquals(2, sent.length())
        assertTrue("$sent", before.getJSONObject(1).similarTo(sent.getJSONObject(0)))
        assertTrue("$sent", before.getJSONObject(2).similarTo(sent.getJSONObject(1)))
    }

    @Test
    fun d2new04_aListChangedOnTheComputerReplacesTheOldOne() = runTest {
        val live = attachLive()
        live.emitBot { put("approvedFallbacks", desktopBackups()) }
        live.load()
        live.emitBot()
        assertTrue(live.load().goatBot.backupModels.isEmpty())
    }

    @Test
    fun d2new23_separateMemoryFollowsTheComputer() = runTest {
        val live = attachLive()
        live.emitBot { put("excludeSharedMemory", true) }
        assertTrue(live.load().goatBot.keepMemorySeparate)
        live.emitBot()
        assertFalse(live.load().goatBot.keepMemorySeparate)
    }

    @Test
    fun d2new23_aChangeMadeHereCountsUntilTheComputerSendsTheBotAgain() = runTest {
        val live = attachLive()
        live.emitBot()
        live.load()
        live.service.apply(SettingsMutation.Toggle(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX + "goat", true))
        assertTrue(live.load().goatBot.keepMemorySeparate)
        live.emitBot()
        assertFalse(live.load().goatBot.keepMemorySeparate)
    }

    // ---- D2-NEW-18: reading a chat reaches the computer ----

    @Test
    fun d2new18_openingAChatNamesTheLastLineThatWasRead() = runTest {
        val live = attachLive()
        live.emitBot()
        val chat = live.chat()
        opened(chat)
        live.emitLines("thr-main", 41, 42)
        chat.markVisited("thr-main", 1_000L)
        val sent = live.sent("mark_read").single()
        assertEquals("thr-main", sent.getString("threadId"))
        assertEquals("The computer refuses mark_read without seq", 42L, sent.optLong("seq"))
    }

    @Test
    fun d2new18_aSavedPageDoesNotMarkNewerMessagesAsRead() = runTest {
        val live = attachLive()
        live.emitBot()
        live.refuse += "read_page"
        val chat = live.chat()
        opened(chat)
        live.emitLines("thr-main", 42)
        chat.markVisited("thr-main", 1_000L)
        assertTrue("The newest messages never showed", live.sent("mark_read").isEmpty())
        live.refuse -= "read_page"
        val leave = GoatBotOnScreenTracker.markOnScreen(ENV, "thr-main")
        opened(chat)
        leave()
        assertEquals("Said once they did", 42L, live.sent("mark_read").single().getLong("seq"))
    }

    @Test
    fun d2new18_aReadMarkTheComputerDidNotTakeIsSentAgain() = runTest {
        val live = attachLive()
        live.emitBot()
        val chat = live.chat()
        opened(chat)
        live.emitLines("thr-main", 7)
        live.refuse += "mark_read"
        chat.markVisited("thr-main", 1_000L)
        assertEquals(1, live.sent("mark_read").size)
        live.refuse -= "mark_read"
        opened(chat)
        assertEquals("Sent again with the next load", 2, live.sent("mark_read").size)
        opened(chat)
        assertEquals("And only once", 2, live.sent("mark_read").size)
    }

    // ---- D2-NEW-10: Snooze and Mute on a briefing ----

    @Test
    fun d2new10_aSnoozedItemLeavesTheBriefingAndStaysAwayAfterTheChatIsOpenedAgain() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["proactive_action"] = { briefingAnswer() }
        val ui = renderChat(live)
        ui.await("the briefing") { ui.has("CI is red") }
        ui.click("Snooze, CI is red")
        ui.click("1 hour")
        ui.await("the snoozed item to leave") { !ui.has("CI is red") }
        assertTrue("The others stay", ui.has("Ana asked"))
        val again = renderChat(live)
        again.await("the briefing") { again.has("Ana asked") }
        assertFalse("The computer sends the same briefing again", again.has("CI is red"))
    }

    @Test
    fun d2new10_muteHidesEveryItemOfThatSource() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["proactive_action"] = { briefingAnswer() }
        val ui = renderChat(live)
        ui.await("the briefing") { ui.has("Ana asked") }
        ui.click("Mute, Ana asked about the release")
        ui.await("both items of the channel to leave") { !ui.has("Ana asked") && !ui.has("Bo asked") }
        assertTrue(ui.has("CI is red"))
    }

    @Test
    fun d2new10_aRefusedSnoozeHidesNothing() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["proactive_action"] = { action ->
            if (action.getJSONObject("action").getString("action") == "snooze_item") null else briefingAnswer()
        }
        val ui = renderChat(live)
        ui.await("the briefing") { ui.has("CI is red") }
        ui.click("Snooze, CI is red")
        ui.click("1 hour")
        ui.await("the refusal") { ui.has("The host couldn't complete this request.") }
        assertTrue(ui.has("CI is red"))
    }

    // ---- In-app pull request and issue links from a briefing ----

    private val widgetsPullRequest =
        GoatRoute.PullRequest(ENV, "proj-widgets", "Acme/Widgets", 42, host = "github.com", navigationUrl = "https://github.com/Acme/Widgets/pull/42")

    @Test
    fun links_aBriefingsPullRequestOpensInTheApp() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitProjects()
        live.answers["proactive_action"] = { briefingAnswer("https://github.com/Acme/Widgets/pull/42") }
        val navigator = navigatorWith(GoatRouteName.PullRequest)
        val ui = renderChat(live, navigator)
        ui.await("the briefing") { ui.has("CI is red") }
        ui.click("Open PR, CI is red")
        assertEquals(widgetsPullRequest, navigator.topRoute)
        assertTrue("No browser", shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity == null)
    }

    @Test
    fun links_aPullRequestOfAnUnknownRepositoryOpensInTheBrowser() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitProjects()
        live.answers["proactive_action"] = { briefingAnswer("https://github.com/other/repo/pull/7") }
        val navigator = navigatorWith(GoatRouteName.PullRequest)
        val ui = renderChat(live, navigator)
        ui.await("the briefing") { ui.has("CI is red") }
        ui.click("Open PR, CI is red")
        assertEquals(null, navigator.topRoute)
        assertEquals("https://github.com/other/repo/pull/7", shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity?.dataString)
    }

    // ---- CT-15 and A-09: links in the person's own messages ----

    @Test
    fun ct15_aThreadLinkInAMessageReadsAsItsTitleAndOpensTheThread() = runTest {
        val live = attachLive()
        live.emitBot()
        val navigator = navigatorWith(GoatRouteName.Thread)
        val ui = renderChat(live, navigator)
        live.emitUserMessage("thr-main", 5, "Look at [Fix login](goat-thread://v1/thr-main) please")
        ui.await("the message") { ui.has("Look at") }
        assertFalse("No raw link: ${ui.texts()}", ui.has("goat-thread://"))
        assertTrue(ui.has("Look at Fix login please"))
        ui.act("Open Fix login")
        assertEquals("thr-main", ((navigator.topRoute as? GoatRoute.Thread)?.target as? GoatThreadTarget.Existing)?.ref?.threadId)
    }

    @Test
    fun ct15_copyGivesTheTitleAndNotTheAddress() = runTest {
        val live = attachLive()
        live.emitBot()
        val ui = renderChat(live)
        live.emitUserMessage("thr-main", 5, "Look at [Fix login](goat-thread://v1/thr-main)")
        ui.await("the message") { ui.has("Look at") }
        ui.act("Copy")
        val clipboard = RuntimeEnvironment.getApplication().getSystemService(android.content.ClipboardManager::class.java)
        assertEquals("Look at @Fix login", clipboard.primaryClip?.getItemAt(0)?.text.toString())
    }

    @Test
    fun a09_aWebAddressInAMessageOpensInTheAppWhenItCan() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitProjects()
        val navigator = navigatorWith(GoatRouteName.IssueDetail)
        val ui = renderChat(live, navigator)
        live.emitUserMessage("thr-main", 5, "See https://github.com/Acme/Widgets/issues/9, thanks. `https://github.com/Acme/Widgets/issues/1`")
        ui.await("the message") { ui.has("See https") }
        assertFalse("An address in code is not a link", ui.actions().any { it.endsWith("issues/1") })
        ui.act("Open https://github.com/Acme/Widgets/issues/9")
        assertEquals(GoatRoute.IssueDetail(ENV, "proj-widgets", "github.com", "Acme/Widgets", 9), navigator.topRoute)
        assertTrue("The menu of the message stays", "Copy" in ui.actions())
    }

    @Test
    fun a09_anAddressEndsWhereTheSentenceGoesOn() {
        fun addresses(text: String) = GoatBotUserText.linked(text).links.map { it.href }
        assertEquals(listOf("https://a.dev/x"), addresses("(see https://a.dev/x)."))
        assertEquals(listOf("https://en.wikipedia.org/wiki/Goat_(animal)"), addresses("https://en.wikipedia.org/wiki/Goat_(animal)!"))
        assertEquals(listOf("https://a.dev/1", "https://a.dev/2"), addresses("https://a.dev/1, https://a.dev/2"))
        assertEquals(emptyList<String>(), addresses("![img](goat-thread://v1/t) and plain words"))
    }

    @Test
    fun a04_aPullRequestInABotsReplyOpensInTheApp() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitProjects()
        val navigator = navigatorWith(GoatRouteName.PullRequest)
        val ui = renderChat(live, navigator)
        live.emitReply("thr-main", 5, "Opened [the fix](https://github.com/Acme/Widgets/pull/42) and [the docs](https://docs.example/a).")
        ui.await("the reply") { ui.has("Opened") }
        ui.openLink("the fix")
        assertEquals(widgetsPullRequest, navigator.topRoute)
        ui.openLink("the docs")
        val browser = shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity
        assertEquals("https://docs.example/a", browser?.dataString)
    }

    @Test
    fun a19_anInboxQuestionReadsAsMarkdownAndItsLinksOpenInTheApp() = runTest {
        val live = attachLive()
        live.emitProjects()
        live.emitCards(JSONObject().put("id", "thr-9").put("title", "Release").put("status", "idle"))
        val question = JSONObject().put("id", "q1").put("question", "Merge **now**? See [the issue](https://github.com/Acme/Widgets/issues/9)")
            .put("options", JSONArray().put(JSONObject().put("label", "Yes")).put(JSONObject().put("label", "No")))
        live.emitRequests(request("r1", "question", "Merge?", "thr-9") { getJSONObject("pending").put("questions", JSONArray().put(question)) })
        val navigator = navigatorWith(GoatRouteName.IssueDetail)
        val ui = render {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) { InboxScreen(live.client, onOpenPairing = {}, onOpenThread = {}) }
        }
        ui.await("the question") { ui.has("Focus") }
        ui.click("Focus")
        ui.await("the question") { ui.has("Merge") }
        assertFalse("${ui.texts()}", ui.has("**now**"))
        ui.openLink("the issue")
        assertEquals(GoatRoute.IssueDetail(ENV, "proj-widgets", "github.com", "Acme/Widgets", 9), navigator.topRoute)
    }

    @Test
    fun a19_aTaskSummaryReadsAsMarkdown() {
        val ui = render {
            CompositionLocalProvider(LocalGoatNavigator provides navigatorWith()) {
                GoatBotTaskSummaryFold("k", "**Done.** Opened [#9](https://github.com/Acme/Widgets/issues/9)")
            }
        }
        assertTrue("${ui.texts()}", ui.has("Done. Opened") && ui.has("#9") && !ui.has("**"))
    }

    @Test
    fun a04_onlyAKnownRepositorysPageOpensInTheApp() = runTest {
        val live = attachLive()
        fun project(id: String, key: String, archived: Boolean = false) = JSONObject().put("id", id).put("title", id).put("workspaceRoot", "/work/$id")
            .put("archived", archived).put("repositoryIdentity", JSONObject().put("canonicalKey", key))
        live.emit(
            JSONObject().put("type", "projects").put(
                "projects",
                JSONArray().put(project("p0", "github.com/acme/widgets", archived = true)).put(project("p1", "github.com/acme/widgets"))
                    .put(project("p2", "gitlab.example.com/team/sub/app")),
            ).toString(),
        )
        val scope = RichContentScope(host = live.client, environmentId = ENV, threadId = null, machineLabel = "")
        fun route(url: String) = ForgeLinks.route(scope, url)
        val pull = "https://github.com/Acme/Widgets/pull/42/files#diff-1"
        assertEquals("Not the archived project", GoatRoute.PullRequest(ENV, "p1", "Acme/Widgets", 42, "github.com", pull), route(pull))
        val merge = "https://gitlab.example.com/team/sub/app/-/merge_requests/7"
        assertEquals(GoatRoute.PullRequest(ENV, "p2", "team/sub/app", 7, "gitlab.example.com", merge), route(merge))
        assertEquals(GoatRoute.IssueDetail(ENV, "p2", "gitlab.example.com", "team/sub/app", 3), route("https://gitlab.example.com/team/sub/app/-/issues/3"))
        assertEquals(null, route("https://github.com/Acme/Widgets/issues"))
        assertEquals(null, route("https://github.com/other/repo/pull/1"))
        assertEquals("Another host with the same path", null, route("https://evil.example/acme/widgets/pull/42"))
        assertEquals(null, route("https://github.com@evil.example/acme/widgets/pull/42"))
    }

    @Test
    fun a09_aPairingAddressInAMessageOpensNothing() = runTest {
        val live = attachLive()
        live.emitBot()
        val ui = renderChat(live, navigatorWith())
        live.emitUserMessage("thr-main", 5, "See https://goat.si/pair and https://docs.example/a")
        ui.await("the message") { ui.has("See https") }
        ui.act("Open https://goat.si/pair")
        assertEquals(null, shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity)
        ui.act("Open https://docs.example/a")
        assertEquals("https://docs.example/a", shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity?.dataString)
    }

    // ---- D2-NEW-11, 25, 26 and 27: the work of a bot ----

    @Test
    fun d2new11_aWorkRowSaysCodingOrChore() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["list_bot_work"] = { workAnswer(workRow("w1", "Fix login", "working"), workRow("w2", "Plan trip", "working")) }
        live.emitCards(card("w1", "Fix login") { put("botWorkKind", "coding") }, card("w2", "Plan trip") { put("botWorkKind", "general") })
        val tasks = opened(live.chat()).workTasks.associateBy { it.title }
        assertEquals(GoatBotWorkKind.CODING, tasks.getValue("Fix login").workKind)
        assertEquals(GoatBotWorkKind.CHORE, tasks.getValue("Plan trip").workKind)
    }

    @Test
    fun d2new25_aFailedWorkerReadsFailed() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["list_bot_work"] = { workAnswer(workRow("w1", "Fix login", "done"), workRow("w2", "Plan trip", "done")) }
        live.emitCards(card("w1", "Fix login", "failed"), card("w2", "Plan trip", "idle"))
        val tasks = opened(live.chat()).workTasks.associateBy { it.title }
        assertEquals("Failed", tasks.getValue("Fix login").statusLabel)
        assertEquals("Done", tasks.getValue("Plan trip").statusLabel)
        assertEquals(GoatBotWorkSection.FINISHED, tasks.getValue("Fix login").section)
    }

    @Test
    fun d2new26_aWorkerOnAnotherComputerKeepsItsThread() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["list_bot_work"] = { workAnswer(workRow("w9", "Far work", "working").put("machine", "Linux box")) }
        live.emitCards(card("w9", "Far work") { put("machine", JSONObject().put("nodeId", "node-linux").put("name", "Linux box")) })
        val task = opened(live.chat()).workTasks.single()
        assertEquals("node-linux" to "w9", task.ownThread?.let { it.environmentId to it.threadId })
        assertEquals(listOf("Linux box"), task.remoteHosts)
    }

    @Test
    fun d2new27_threadsTheBotLaunchedAreWorkEvenWithoutALedgerRow() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitCards(
            card("w1", "Launched") {
                remove("parent")
                put("launchedBy", JSONObject().put("threadId", "thr-main").put("kind", "launch").put("via", "thread.launch"))
            },
            card("side", "A side chat") { put("sideChatOf", "thr-main") },
            card("other", "Somebody else's") { put("parent", JSONObject().put("threadId", "thr-elsewhere")) },
            card("old", "Archived") { put("archivedAt", "2026-12-20T08:00:00Z") },
        )
        val tasks = opened(live.chat()).workTasks
        assertEquals(listOf("Launched"), tasks.map { it.title })
        assertEquals(GoatBotWorkSection.RUNNING, tasks.single().section)
    }

    @Test
    fun d2new27_theLedgerAndTheCardOfOneThreadAreOneRow() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["list_bot_work"] = { workAnswer(workRow("w1", "Fix login", "no_progress")) }
        live.emitCards(card("w1", "Fix login"))
        assertEquals("Stalled", opened(live.chat()).workTasks.single().statusLabel)
    }

    // ---- D2-NEW-19 and D2-NEW-20: requests the bot waits on are answered in its chat ----

    /** A secret is typed only in the thread, where the route and the address are checked and the screen is protected (#7095). */
    @Test
    fun d2new19_aSecretRequestLeadsToTheThreadOfTheChat() = runTest {
        val live = attachLive()
        live.emitBot()
        val navigator = navigatorWith(GoatRouteName.Thread)
        val ui = renderChat(live, navigator)
        live.emitRequests(request("s1", "secret", "Stripe key") { put("secret", JSONObject().put("kind", "secret")) })
        ui.await("the secret request") { ui.has("Stripe key") }
        ui.click("Open in thread")
        assertEquals("thr-main", ((navigator.topRoute as? GoatRoute.Thread)?.target as? GoatThreadTarget.Existing)?.ref?.threadId)
        assertTrue(live.sent("answer_secret_request").isEmpty())
    }

    @Test
    fun d2new19_aResendAsksBeforeItRunsAgain() = runTest {
        val live = attachLive()
        live.emitBot()
        val ui = renderChat(live)
        live.emitRequests(request("r1", "resend", "Send the message again?"))
        ui.await("the resend request") { ui.has("Send the message again?") }
        ui.click("Drop")
        ui.click("Submit decision")
        assertEquals("dropped", live.sent("resolve_request").single().getString("outcome"))
    }

    @Test
    fun d2new19_aHandoffIsOpenedBeforeItCanBeFinished() = runTest {
        val live = attachLive()
        live.emitBot()
        val ui = renderChat(live)
        live.emitRequests(request("h1", "handoff", "Solve the captcha"))
        ui.await("the handoff") { ui.has("Solve the captcha") }
        assertFalse("Not finished before it was opened", ui.has("completed this step"))
        assertTrue(live.sent("resolve_request").isEmpty())
    }

    @Test
    fun d2new20_everyQuestionOfARequestIsAnsweredAtOnce() = runTest {
        val live = attachLive()
        live.emitBot()
        val ui = renderChat(live)
        live.emitRequests(questions())
        ui.await("both questions") { ui.has("Which region?") && ui.has("Which days?") }
        ui.click("Europe")
        ui.click("Monday")
        ui.click("Friday")
        ui.click("Submit answers")
        val answers = live.sent("resolve_request").single().getJSONObject("answers")
        assertEquals("eu", answers.getString("region"))
        assertEquals("[\"mon\",\"fri\"]", answers.getJSONArray("days").toString())
    }

    @Test
    fun d2new20_aQuestionCanBeDismissedAndShowsOnlyOnce() = runTest {
        val live = attachLive()
        live.emitBot()
        val ui = renderChat(live)
        live.emitQuestionLine("thr-main", 9, "req-q1", "Which region?", "Europe")
        live.emitRequests(questions())
        ui.await("the questions") { ui.has("Which days?") }
        assertEquals("One control for one answer", 1, ui.enabledCount("Europe"))
        ui.click("Dismiss without answering")
        assertEquals("cancel", live.sent("resolve_request").single().getString("outcome"))
    }

    @Test
    fun d2new19_requestsOfOtherThreadsStayInTheInbox() = runTest {
        val live = attachLive()
        live.emitBot()
        val ui = renderChat(live)
        live.emitRequests(request("s1", "secret", "Somebody else's key", "thr-other"), request("r1", "resend", "Mine"))
        ui.await("the bot's own request") { ui.has("Mine") }
        assertFalse(ui.has("Somebody else's key"))
    }

    // ---- GP-11: a session grant for Computer Use ----

    @Test
    fun gp11_aLiveRequestOfTheBotOffersTheSession() = runTest {
        val live = attachLive()
        live.emitBot()
        val viewModel = botViewModel(live)
        fun offered(seq: Long, id: String, change: JSONObject.() -> Unit): List<String> {
            val line = JSONObject().put("seq", seq).put("type", "request.opened").put("at", "2026-12-23T08:00:00Z").put("requestId", id)
                .put("kind", "approval").put("requestKind", "permission").put("summary", "Control Safari").apply(change)
            live.emit(JSONObject().put("type", "thread_event_batch").put("threadId", "thr-main").put("lines", JSONArray().put(line)).toString())
            settle()
            return viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.Approval>().last { it.request.requestId == id }.request.effectiveOptions.map { it.label }
        }
        val app = JSONObject().put("app", "Safari")
        assertEquals(listOf("Allow once", "Always allow this session", "Decline"), offered(5, "cua_1") { put("computerUseApp", app) })
        assertFalse("Always allow this session" in offered(6, "cua_2") { put("computerUseApp", app).put("codeCellApproval", JSONObject().put("cell", "1")) })
    }

    @Test
    fun gp11_computerUseOffersTheSessionInTheBotChatAndInTheInbox() {
        fun chat(id: String, detail: String) =
            GoatBotApprovalOptions.fallback(GoatBotApprovalRequest(id, GoatBotApprovalKind.COMPUTER_USE, "Computer use: Safari", detail)).map { it.id to it.label }
        fun inbox(id: String, detail: String) = inboxFocusApprovalOptions(
            InboxQueueItem("i", InboxQueueKind.APPROVAL, ENV, "Mac", "T", "T", requestId = id, detail = detail, approvalAppName = "Computer use: Safari"),
        ).map { it.decision to it.label }
        val session = listOf("accept" to "Allow once", "acceptForSession" to "Always allow this session", "decline" to "Decline")
        val once = listOf("accept" to "Allow once", "decline" to "Decline")
        assertEquals(session, chat("cua_1", "Click the button"))
        assertEquals(session, inbox("cua_1", "Click the button"))
        assertEquals("A single call has no session", once, chat("cua_2", "This exact single call only"))
        assertEquals(once, inbox("cua_2", "This exact single call only"))
        assertEquals("Resume", chat("cua_3", "Paused, you used the screen").first().second)
    }

    // ---- BO-03: the tools a bot may use ----

    @Test
    fun bo03_aMembersToolListsAreEditedWithoutLosingTheOtherKind() = runTest {
        val live = attachLive()
        val tools = JSONObject().put("mcpServers", JSONArray(listOf("github"))).put("skills", JSONObject().put("except", JSONArray(listOf("deploy"))))
        live.emitMember(tools)
        live.emitToolSupport(true)
        val ui = renderMemberEditor(live)
        assertTrue("${ui.texts()}", ui.has("Allowed MCP servers") && ui.has("Skills to leave out"))
        ui.type("Allowed MCP servers", "github\n linear \ngithub")
        assertFalse("Allowing more stops nothing", ui.has("Saving stops"))
        ui.click("Save")
        val sent = live.sent("update_bot").single()
        assertEquals("scout", sent.getString("botId"))
        assertEquals("""["github","linear"]""", sent.getJSONObject("tools").getJSONArray("mcpServers").toString())
        assertEquals("""{"except":["deploy"]}""", sent.getJSONObject("tools").getJSONObject("skills").toString())
    }

    @Test
    fun bo03_limitingTheMainBotWarnsThatItsWorkStops() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitToolSupport(true)
        live.answers["update_bot"] = { JSONObject().put("bot", JSONObject(it.toString()).put("role", "main")).toString() }
        val ui = renderMainEditor(live)
        ui.click("Allow all skills")
        ui.type("Allowed skills", "review")
        assertTrue("${ui.texts()}", ui.has("Saving stops GOAT's running work."))
        ui.click("Save")
        val sent = live.sent("update_bot").single().getJSONObject("tools")
        assertEquals("all", sent.getString("mcpServers"))
        assertEquals("""["review"]""", sent.getJSONArray("skills").toString())
    }

    @Test
    fun bo03_aComputerThatCannotLimitToolsSaysSo() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitToolSupport(false)
        val ui = renderMainEditor(live)
        assertTrue("${ui.texts()}", ui.has("This host can't limit a bot's tools."))
        assertFalse(ui.has("Allow all skills"))
    }

    // ---- BO-12: channels and bots by name ----

    @Test
    fun bo12_aChannelAndItsBotAreChosenByName() = runTest {
        val live = attachLive()
        live.emitMember(JSONObject())
        val ui = renderChannels(live, scopes = listOf("C0000000001" to "general", "C0000000002" to "deploys"))
        ui.click("Bot bindings: 0")
        ui.await("the channels") { ui.has("general") }
        ui.type("Search channels or enter an ID", "dep")
        assertFalse("${ui.texts()}", ui.has("general"))
        ui.click("deploys")
        ui.click("Scout")
        ui.click("Add binding")
        val binding = live.channelRequest("update_routing").getJSONArray("botBindings").getJSONObject(0)
        assertEquals(listOf("C0000000002", "scout", "deploys"), listOf("scopeId", "botId", "label").map(binding::getString))
    }

    @Test
    fun bo12_aTypedIdStillWorksWhenTheComputerNamesNoChannels() = runTest {
        val live = attachLive()
        live.emitMember(JSONObject())
        val ui = renderChannels(live, scopes = null)
        ui.click("Bot bindings: 0")
        ui.type("Search channels or enter an ID", "c0000000009")
        ui.click("Scout")
        ui.click("Add binding")
        assertEquals("C0000000009", live.channelRequest("update_routing").getJSONArray("botBindings").getJSONObject(0).getString("scopeId"))
    }

    @Test
    fun bo12_theChannelsItListensToCanBeLimited() = runTest {
        val live = attachLive()
        val ui = renderChannels(live, scopes = listOf("C0000000001" to "general", "C0000000002" to "deploys"))
        ui.click("Channel scope")
        ui.click("Listed only")
        ui.await("the channels") { ui.has("deploys") }
        ui.click("deploys")
        ui.click("Save routing")
        val sent = live.channelRequest("update_routing")
        assertEquals("listed", sent.getString("channelScope"))
        assertEquals("""["C0000000002"]""", sent.getJSONArray("allowedScopeIds").toString())
        assertFalse("The bindings stay as they are", sent.has("botBindings"))
    }

    // ---- GP-06, GP-17, D3-NEW-14, D3-NEW-16: connectors ----

    private fun Live.showConnector() {
        val linear = connector("linear", "connected").put("customInstructions", "Use the ENG team")
            .put("accounts", JSONArray(listOf(JSONObject().put("id", "work").put("label", "Work").put("isDefault", true), JSONObject().put("id", "home").put("label", "Home"))))
        snapshot.put("connectors", JSONArray().put(linear))
            .put("channels", JSONArray().put(JSONObject().put("platform", "github").put("displayName", "GitHub").put("connected", true)))
            .put(
                "connectorTools",
                JSONObject().put(
                    "linear",
                    JSONArray(listOf("list_issues" to "read_only", "create_issue" to "write").map { (name, kind) -> JSONObject().put("toolName", name).put("actionClass", kind) }),
                ),
            )
            .put("toolTiers", JSONArray().put(JSONObject().put("connectorId", "linear").put("toolName", "list_issues").put("tier", "always_allow")))
    }

    @Test
    fun gp06_eachToolCanAskOrBeBlocked() = runTest {
        val live = attachLive()
        live.showConnector()
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the connector") { ui.has("Tool approvals") }
        ui.click("Tool approvals")
        assertTrue("${ui.texts()}", ui.has("create_issue") && ui.has("list_issues"))
        assertEquals("A write tool cannot run without asking", 1, ui.enabledCount("Always allow"))
        ui.clickEnabled("Block", index = 1)
        val blocked = live.posts("/api/connectors/tool-tiers").single()
        assertEquals(listOf("linear", "create_issue", "blocked"), listOf("connectorId", "toolName", "tier").map(blocked::getString))
        // The page takes the next change once the connectors are read again, and that measures files on a real thread.
        ui.await("the first change") { ui.isEnabled("Use current rules") }
        ui.click("Use current rules")
        assertTrue("The saved choice of the other tool is removed", live.posts("/api/connectors/tool-tiers").last().isNull("tier"))
    }

    @Test
    fun gp06_theDefaultForWriteToolsAccountsAndInstructionsAreChanged() = runTest {
        val live = attachLive()
        live.showConnector()
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the connector") { ui.has("Default for write tools") }
        ui.click("Ask every time")
        assertEquals("needs_approval", live.posts("/api/connectors/default-write-tier").single().getString("tier"))
        ui.click("Accounts")
        ui.await("the first change") { ui.isEnabled("Set default") }
        ui.click("Set default")
        val action = live.posts("/api/connectors/update").last().getJSONObject("accountAction")
        assertEquals("set_default" to "home", action.getString("action") to action.getString("accountId"))
        ui.click("Custom instructions")
        assertFalse("Nothing to save yet", ui.isEnabled("Save instructions"))
        ui.type("Custom instructions", "Use the OPS team")
        ui.await("the second change") { ui.isEnabled("Save instructions") }
        ui.click("Save instructions")
        assertEquals("Use the OPS team", live.posts("/api/connectors/update").last().getString("customInstructions"))
    }

    @Test
    fun gp17_thePageNamesTheComputerItChanges() = runTest {
        val live = attachLive()
        live.showConnector()
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the connector") { ui.has("INSTALLED CONNECTORS (1)") }
        assertTrue("${ui.texts()}", ui.has("Mac Studio"))
    }

    @Test
    fun d3new14_gitHubIsNoConnectorEvenWhenAnOlderComputerListsIt() = runTest {
        val live = attachLive()
        live.showConnector()
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the connector") { ui.has("INSTALLED CONNECTORS (1)") }
        ui.scrollTo("Telegram")
        assertEquals("Slack, Discord and Telegram", 3, ui.texts().count { it == "Not connected" })
        assertFalse("${ui.texts()}", ui.has("GitHub") || ui.has("Open Source Control"))
    }

    @Test
    fun d3new16_theWholeAddressFinishesASignIn() = runTest {
        val live = attachLive()
        live.showConnector()
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the connector") { ui.has("INSTALLED CONNECTORS (1)") }
        ui.scrollTo("Sign-in page did not load?")
        ui.click("Sign-in page did not load?")
        val address = "http://127.0.0.1:41999/api/mcp/oauth/callback?code=c1&state=st-1&iss=https%3A%2F%2Flinear.app"
        ui.type("Address from the browser", " $address ")
        ui.click("Complete sign-in")
        val sent = live.posts("/api/connectors/oauth/complete").single()
        assertEquals(address, sent.getString("callbackUrl"))
        assertEquals(1, sent.length())
    }

    @Test
    fun bo12_theChannelsChosenEarlierAreStillThere() = runTest {
        val live = attachLive()
        val ui = renderChannels(live, scopes = listOf("C0000000001" to "general", "C0000000002" to "deploys")) { put("allowedScopeIds", JSONArray(listOf("C0000000001"))) }
        ui.click("Channel scope")
        ui.click("Listed only")
        ui.await("the channels") { ui.has("deploys") }
        ui.click("deploys")
        ui.click("Save routing")
        assertEquals("""["C0000000001","C0000000002"]""", live.channelRequest("update_routing").getJSONArray("allowedScopeIds").toString())
    }

    // ---- BO-05: cache warmth ----

    private fun Live.emitCacheSupport() = emit(
        JSONObject().put("type", "host_status").put("botChannels", true).put("botTurnEconomy", true).put("botCacheKeepwarm", true).toString(),
    )

    @Test
    fun bo05_theCacheStaysWarmAsLongAsChosen() = runTest {
        val live = attachLive()
        live.emitBot { put("cachePolicy", JSONObject().put("keepwarmWindowMinutes", 180).put("expiryCompactionEnabled", true)) }
        live.emitCacheSupport()
        val ui = renderPage(live, SettingsRoute.GOAT_BOT)
        ui.scrollTo("Keep cache warm")
        assertTrue("${ui.texts()}", ui.isSelected("3h"))
        ui.click("12h")
        fun sent() = live.sent("update_bot").last().getJSONObject("cachePolicy")
        assertEquals(720, sent().getInt("keepwarmWindowMinutes"))
        assertTrue("The other half of the setting stays", sent().getBoolean("expiryCompactionEnabled"))
        assertTrue(ui.isSelected("12h"))
        ui.click("Off")
        assertFalse("Off is said by leaving the time out", sent().has("keepwarmWindowMinutes"))
    }

    @Test
    fun bo05_aComputerWithoutItShowsNothing() = runTest {
        val live = attachLive()
        live.emitBot()
        live.emitToolSupport(true)
        val ui = renderPage(live, SettingsRoute.GOAT_BOT)
        ui.scrollTo("Fast replies")
        assertFalse(ui.has("Keep cache warm"))
    }

    // ---- BO-16: chat names ----

    @Test
    fun bo16_aChatIsRenamedFromItsTab() = runTest {
        val live = attachLive()
        live.emitBot { put("chatTabs", JSONArray().put(JSONObject().put("threadId", "thr-two"))) }
        live.emitCards(
            JSONObject().put("id", "thr-main").put("title", "GOAT").put("kind", "bot").put("botId", "goat").put("status", "idle"),
            JSONObject().put("id", "thr-two").put("title", "Release plan").put("kind", "bot").put("botId", "goat").put("status", "idle"),
        )
        val ui = renderChat(live)
        ui.await("the tabs") { ui.has("Chat 1") }
        assertTrue("A tab has its thread's title: ${ui.texts()}", ui.has("Release plan"))
        ui.longClick("Release plan")
        ui.type("Chat name", " Launch plan ")
        ui.click("Save")
        val sent = live.sent("rename_thread").single()
        assertEquals("thr-two" to "Launch plan", sent.getString("threadId") to sent.getString("title"))
    }

    // ---- D1-NEW-19, D1-NEW-20: the bot chat on a slow connection ----

    @Test
    fun d1new19_aFirstPageThatDoesNotArriveIsAnErrorAndNotAnEmptyChat() = runTest {
        keepPages()
        val live = attachLive()
        live.emitBot()
        live.refuse += "read_page"
        val viewModel = botViewModel(live)
        val failed = GoatBotEmptyStateResolver.resolve(viewModel.uiState.value, "GOAT")
        assertTrue("$failed", failed is GoatBotEmptyState.Error)
        live.refuse -= "read_page"
        live.answers["read_page"] = { page("Hello again") }
        viewModel.load()
        settle()
        assertTrue(viewModel.uiState.value.snapshot!!.entries.any { it is GoatBotEntry.User && it.text == "Hello again" })
    }

    @Test
    fun d1new20_theSavedMessagesShowWhileTheComputerStillAnswers() = runTest {
        keepPages()
        val first = attachLive()
        first.emitBot()
        first.answers["read_page"] = { page("Kept on the phone") }
        botViewModel(first)
        // The next run of the app starts with what the phone saved.
        val next = attachLive()
        next.emitBot()
        lateinit var viewModel: GoatBotFullViewModel
        var shownMeanwhile: List<String>? = null
        next.answers["read_page"] = {
            shownMeanwhile = viewModel.uiState.value.snapshot?.entries.orEmpty().filterIsInstance<GoatBotEntry.User>().map { it.text }
            null
        }
        viewModel = GoatBotFullViewModel(service = next.chat())
        viewModel.load()
        settle()
        assertEquals(listOf("Kept on the phone"), shownMeanwhile)
        val state = viewModel.uiState.value
        assertTrue("They stay after a failure", state.snapshot!!.entries.any { it is GoatBotEntry.User && it.text == "Kept on the phone" })
        assertEquals("Couldn't load messages from GOAT.", state.actionErrorMessage)
    }

    // ---- D1-NEW-21: the Inbox before the first answer ----

    @Test
    fun d1new21_theInboxLoadsUntilTheComputerSentItsRequests() = runTest {
        val live = attachLive()
        val ui = render {
            CompositionLocalProvider(LocalGoatNavigator provides navigatorWith()) { InboxScreen(live.client, onOpenPairing = {}, onOpenThread = {}) }
        }
        val loading = RuntimeEnvironment.getApplication().getString(R.string.inbox_queue_loading)
        assertTrue("${ui.texts()}", ui.has(loading))
        live.emitRequests()
        ui.await("the empty Inbox") { !ui.has(loading) }
    }

    // ---- D2-NEW-07: large photos ----

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun d2new07_aPhotoOverTheLimitIsMadeSmaller() = runTest {
        val random = java.util.Random(7)
        val pixels = IntArray(2100 * 2100) { random.nextInt() or (0xFF shl 24) }
        val photo = File(RuntimeEnvironment.getApplication().cacheDir, "big.png")
        photo.outputStream().use { Bitmap.createBitmap(pixels, 2100, 2100, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, it) }
        assertTrue("The test needs a photo over 10 MB: ${photo.length()}", photo.length() > COMPOSER_MAX_IMAGE_BYTES)
        val result = resolveGoatBotAttachmentFromUri(RuntimeEnvironment.getApplication(), Uri.fromFile(photo), true, null, UnconfinedTestDispatcher(testScheduler))
        assertEquals(null, result.errorMessage)
        val attachment = result.attachment!!
        assertTrue("${attachment.sizeBytes}", attachment.sizeBytes in 1..COMPOSER_MAX_IMAGE_BYTES)
        assertEquals("image/jpeg" to "big.jpg", attachment.mimeType to attachment.name)
    }

    // ---- D2-NEW-21: files written offline ----

    @Test
    fun d2new21_aMessageWithAFileWaitsOnThePhoneWhileTheComputerIsAway() = runTest {
        val live = attachLive()
        live.emitBot()
        val viewModel = botViewModel(live)
        live.disconnect()
        settle()
        val note = File(RuntimeEnvironment.getApplication().filesDir, "plan.txt").apply { writeText("plan") }
        viewModel.addAttachments(listOf(GoatBotDraftAttachment("a1", "plan.txt", "text/plain", 4, uriString = Uri.fromFile(note).toString(), isImage = false)))
        viewModel.updateComposer("Read this when you are back")
        assertTrue("Send must be offered", viewModel.uiState.value.canSubmit)
        viewModel.send()
        settle()
        val kept = JSONObject(live.bridge.outbox.single().payloadJson)
        assertEquals("Read this when you are back", kept.getJSONObject("params").getString("text"))
        assertEquals("plan.txt", kept.getJSONArray("pendingAttachments").getJSONObject(0).getString("name"))
        assertEquals("", viewModel.uiState.value.composerText)
        assertTrue(viewModel.uiState.value.attachments.isEmpty())
        val row = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.User>().single()
        assertEquals(GoatBotDelivery.QUEUED to listOf("plan.txt"), row.delivery to row.attachments.map { it.name })
    }

    // ---- D2-NEW-22: a message the computer holds ----

    @Test
    fun d2new22_aQueuedMessageIsEditedInPlace() = runTest {
        val live = attachLive()
        live.emitBot()
        val viewModel = botViewModel(live)
        live.emitQueued("inp-1", "Later please")
        settle()
        val queued = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.User>().single { it.text == "Later please" }
        assertEquals(GoatBotDelivery.QUEUED, queued.delivery)
        assertTrue("Edit is offered", queued.canReturnToComposer)
        viewModel.editFailedMessage(queued.id)
        settle()
        assertEquals("Later please", viewModel.uiState.value.composerText)
        assertEquals(queued.id, viewModel.uiState.value.editingQueuedId)
        assertTrue("The message keeps its place and its files", live.sent("cancel_queued").isEmpty())
        viewModel.updateComposer("Later, but carefully")
        viewModel.send()
        settle()
        val sent = live.sent("edit_queued").single()
        assertEquals("inp-1" to "Later, but carefully", sent.getString("inputId") to sent.getString("text"))
        assertTrue("It is no new message", live.sent("send_input").isEmpty())
        assertEquals("", viewModel.uiState.value.composerText)
    }

    @Test
    fun d2new22_aRefusedEditKeepsTheWords() = runTest {
        val live = attachLive()
        live.emitBot()
        val viewModel = botViewModel(live)
        live.emitQueued("inp-1", "Later please")
        settle()
        viewModel.editFailedMessage(viewModel.uiState.value.snapshot!!.entries.last { it is GoatBotEntry.User }.id)
        settle()
        live.refuse += "edit_queued"
        viewModel.updateComposer("Changed")
        viewModel.send()
        settle()
        assertEquals("Changed", viewModel.uiState.value.composerText)
        assertTrue("${viewModel.uiState.value.actionErrorMessage}", !viewModel.uiState.value.actionErrorMessage.isNullOrBlank())
    }

    @Test
    fun d2new22_anEditStaysWithItsChat() = runTest {
        val live = attachLive()
        live.emitBot { put("chatTabs", JSONArray().put(JSONObject().put("threadId", "thr-two"))) }
        val viewModel = botViewModel(live)
        live.emitQueued("inp-1", "Later please")
        settle()
        viewModel.editFailedMessage(viewModel.uiState.value.snapshot!!.entries.last { it is GoatBotEntry.User }.id)
        val other = viewModel.uiState.value.snapshot!!.chatTabs.single { it.threadId == "thr-two" }
        viewModel.selectChatTab(other.tabId, other.threadId)
        settle()
        assertEquals("thr-two", viewModel.uiState.value.snapshot!!.activeThreadId)
        assertEquals("The text of another chat's message must not be sent here", "" to null, viewModel.uiState.value.run { composerText to editingQueuedId })
    }

    @Test
    fun d2new22_anEditOutlivesALostConnection() = runTest {
        val live = attachLive()
        live.emitBot { put("chatTabs", JSONArray().put(JSONObject().put("threadId", "thr-two"))) }
        live.emitCards(
            JSONObject().put("id", "thr-two").put("title", "Other").put("kind", "bot").put("botId", "goat").put("status", "idle").put("updatedAt", "2026-12-23T09:00:00Z"),
            JSONObject().put("id", "thr-main").put("title", "GOAT").put("kind", "bot").put("botId", "goat").put("status", "idle").put("updatedAt", "2026-12-23T07:00:00Z"),
        )
        val viewModel = botViewModel(live)
        live.emitQueued("inp-1", "Later please")
        settle()
        viewModel.editFailedMessage("inp-1")
        viewModel.updateComposer("Later, but carefully")
        live.disconnect()
        settle()
        viewModel.load()
        settle()
        assertEquals("thr-main", viewModel.uiState.value.snapshot!!.activeThreadId)
        assertEquals("Later, but carefully", viewModel.uiState.value.composerText)
    }

    @Test
    fun d2new22_anEditThatCameTooLateIsNotSentAsASecondMessage() = runTest {
        val live = attachLive()
        live.emitBot()
        val viewModel = botViewModel(live)
        live.emitQueued("inp-1", "Later please")
        settle()
        viewModel.editFailedMessage(viewModel.uiState.value.snapshot!!.entries.last { it is GoatBotEntry.User }.id)
        viewModel.updateComposer("Later, but carefully")
        live.emit("""{"type":"thread_event_batch","threadId":"thr-main","lines":[
            {"seq":4,"type":"input.changed","inputId":"inp-1","cancelled":true,"at":"2026-12-23T08:00:02Z"}]}""")
        settle()
        viewModel.send()
        settle()
        assertTrue("${live.sent("send_input")}", live.sent("send_input").isEmpty())
        assertEquals("Later, but carefully", viewModel.uiState.value.composerText)
        assertFalse(viewModel.uiState.value.actionErrorMessage.isNullOrBlank())
        viewModel.send()
        settle()
        assertEquals("Sent once the person asks for it", 1, live.sent("send_input").size)
    }

    @Test
    fun d2new22_anEditNamesTheQueueItWasMadeIn() = runTest {
        val live = attachLive()
        live.emitBot()
        live.answers["read_page"] = { """{"lines":[{"seq":1,"type":"checkpoint","at":"2026-12-23T08:00:00Z","fold":{"queueRevision":7,"queuedInputs":[{"inputId":"inp-1","text":"Later please"}]}}],"hasMore":false}""" }
        val viewModel = botViewModel(live)
        val revision = ServerQueueAndHoldStore.queueRevisionFor(HostScopedThreadId.format(ENV, "thr-main"))
        assertEquals(7L, revision)
        viewModel.editFailedMessage("inp-1")
        viewModel.updateComposer("Changed")
        viewModel.send()
        settle()
        assertEquals(7L, live.sent("edit_queued").single().optLong("expectedQueueRevision"))
    }

    @Test
    fun d2new21_aFileWithoutTextCanBeTriedAgain() {
        val file = GoatBotUserAttachment("a1", "photo.jpg", "image/jpeg", "1 KB", true, 1_024L)
        val failed = GoatBotEntry.User("outbox-1", "", 1L, GoatBotDelivery.FAILED, attachments = listOf(file))
        val snapshot = GoatBotFullSnapshot("GOAT", "Mac", true, listOf(failed), emptyList(), environmentId = ENV, activeThreadId = "thr-main")
        val tried = mutableListOf<String>()
        val calls = GoatBotQueueCalls(
            cancel = { _, _ -> CoreActionResult.Accepted },
            retry = { _, id -> CoreActionResult.Accepted.also { tried += id } },
            edit = { _, _, _ -> CoreActionResult.Accepted },
        )
        val viewModel = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = snapshot), queueCalls = calls)
        viewModel.load()
        settle()
        viewModel.retryMessage("outbox-1")
        settle()
        assertEquals(listOf("outbox-1"), tried)
    }

    // ---- BO-14: bot search ----

    @Test
    fun bo14_theSearchFindsABotByNameAndByItsLastLine() = runTest {
        val live = attachLive()
        val ui = renderBots(live)
        ui.await("the roster") { ui.has("Scout") && ui.has("Archivist") }
        assertFalse("No search row until it is asked for", ui.has("Clear bot search") || ui.fieldExists("Search bots"))
        ui.click("Search bots")
        assertTrue("The button closes the search now", ui.has("Cancel search"))
        ui.type("Search bots", "sco")
        ui.await("only Scout") { ui.has("Scout") && !ui.has("Archivist") }
        ui.type("Search bots", "nobody")
        ui.await("the empty result") { ui.has("No bots match") }
        ui.click("Cancel search")
        ui.await("the whole roster again") { ui.has("Scout") && ui.has("Archivist") && !ui.has("Cancel search") }
    }

    @Test
    fun connectAppsOpensFromTheHeaderAndHasNoCardUnderTheBots() = runTest {
        val live = attachLive()
        live.snapshot.put("connectors", JSONArray().put(connector("linear", "connected")).put(connector("notion", "connected"))).put("catalog", JSONArray())
        val ui = renderShell(live)
        ui.await("the roster") { ui.has("Scout") }
        assertFalse("A card under the bots: ${ui.texts()}", ui.has("Let your bots work with mail, calendars and documents."))
        assertEquals("One way in: ${ui.texts()}", 1, ui.texts().count { it.startsWith("Connect apps") })
        assertFalse("The sheet is closed: ${ui.texts()}", ui.has("2 connected"))
        ui.click("Connect apps")
        ui.await("the sheet") { ui.has("2 connected") }
        ui.click("Close")
        assertFalse(ui.has("2 connected"))
    }

    @Test
    fun anAppThatNeedsASignInMarksTheHeaderAndAddsNoCard() = runTest {
        val live = attachLive()
        val signedOut = JSONObject().put("id", "work").put("label", "Work").put("isDefault", true).put("needsSignIn", true)
        live.snapshot.put("machineId", ENV)
        live.snapshot.put("connectors", JSONArray().put(connector("linear", "connected").put("accounts", JSONArray().put(signedOut)))).put("catalog", JSONArray())
        val ui = renderShell(live)
        ui.await("the mark on the plug") { ui.isEnabled("Connect apps, sign-in needed") }
        assertTrue("${ui.texts()}", ui.has("Scout"))
        assertEquals("One way in: ${ui.texts()}", 1, ui.texts().count { it.startsWith("Connect apps") })
        ui.click("Connect apps, sign-in needed")
        ui.await("the sheet") { ui.has("0 connected") }
    }

    @Test
    fun aConnectedComputerWithoutBotsSaysSoAndOffersARefresh() = runTest {
        val live = attachLive()
        val ui = renderShell(live, bots = emptyList())
        ui.await("the empty roster") { ui.has("No bots available yet.") }
        assertTrue("${ui.texts()}", ui.isEnabled("Refresh") && ui.isEnabled("Connect apps"))
    }

    // ---- GP-08: a command card with text in the composer ----

    @Test
    fun gp08_aCommandCardSaysWhyItCannotFillTheComposer() = runTest {
        val live = attachLive()
        live.emitBot()
        val viewModel = GoatBotFullViewModel(service = live.chat())
        shadowOf(Looper.getMainLooper()).idle()
        viewModel.updateComposer("half a thought")
        val scope = goatBotRichContentScope(live.client, viewModel.uiState.value.snapshot, navigatorWith(), viewModel)
        assertEquals(false, scope.onGenUiComposerPrefill?.invoke("git status"))
        assertTrue("The person is told", viewModel.uiState.value.draftOccupiedAlertVisible)
        assertEquals("half a thought", viewModel.uiState.value.composerText)
    }

    // ---- Harness ----

    private fun request(id: String, kind: String, title: String, thread: String = "thr-main", change: JSONObject.() -> Unit = {}) = JSONObject().put("id", id)
        .put("source", "pending_request").put("kind", kind).put("title", title).put("status", "open")
        .put("createdAt", "2026-12-23T08:00:00Z").put("updatedAt", "2026-12-23T08:00:00Z")
        .put("pending", JSONObject().put("threadId", thread).put("requestId", "req-$id")).apply(change)

    private fun questions(): JSONObject {
        fun option(value: String, label: String) = JSONObject().put("value", value).put("label", label)
        val region = JSONObject().put("id", "region").put("question", "Which region?").put("options", JSONArray().put(option("eu", "Europe")).put(option("us", "America")))
        val days = JSONObject().put("id", "days").put("question", "Which days?").put("multiSelect", true)
            .put("options", JSONArray().put(option("mon", "Monday")).put(option("fri", "Friday")))
        return request("q1", "question", "Two questions") { getJSONObject("pending").put("questions", JSONArray().put(region).put(days)) }
    }

    private suspend fun renderMemberEditor(live: Live): Ui {
        val snapshot = (live.client.goatBotFull("scout", ENV).loadSnapshot() as M4CResult.Success).value
        val scope = goatBotRichContentScope(live.client, snapshot, navigatorWith(), GoatBotFullViewModel(service = live.chat()))
        return render {
            CompositionLocalProvider(LocalRichContentScope provides scope) { MemberBotEditorSheet(snapshot, onClose = {}, onSaved = {}) }
        }
    }

    private fun renderMainEditor(live: Live): Ui {
        val service = live.service as LiveSettingsSuiteService
        val saved = service.mainBotDraftImpl(ENV, SettingsGoatBotPrefs(mainBotName = "GOAT"))
        return render { BotProfileEditorSheet(saved, ENV, null, onDismiss = {}, onSave = { service.saveMainBotImpl(ENV, it) }) }
    }

    /** The Channels page with one Slack workspace. Without [scopes] the computer cannot list the channels. */
    private fun renderChannels(live: Live, scopes: List<Pair<String, String>>?, change: JSONObject.() -> Unit = {}): Ui {
        val connection = JSONObject().put("connectionId", "slack-1").put("platform", "slack").put("mode", "byob").put("status", "connected")
            .put("displayName", "Acme").put("channelScope", "all").apply(change)
        live.answers["bot_channel"] = { params ->
            val answer = when (params.getJSONObject("request").getString("op")) {
                "list_connections" -> JSONObject().put("kind", "connections").put("connections", JSONArray().put(connection))
                "list_scopes" -> scopes?.let { all ->
                    JSONObject().put("kind", "scopes").put("scopes", JSONArray(all.map { (id, name) -> JSONObject().put("id", id).put("name", name) }))
                }
                else -> JSONObject().put("kind", "connection").put("connection", connection)
            }
            answer?.let { JSONObject().put("botChannel", it).toString() }
        }
        return renderPage(live, SettingsRoute.CHANNELS).also { ui -> ui.await("the workspace") { ui.has("Bot bindings") } }
    }

    private fun page(text: String): String {
        val item = JSONObject().put("id", "u1").put("messageId", "in1").put("type", "user_message").put("text", text)
        val line = JSONObject().put("seq", 1).put("type", "item.completed").put("at", "2026-12-23T08:00:00Z").put("item", item)
        return JSONObject().put("lines", JSONArray().put(line)).put("hasMore", false).toString()
    }

    /** The pages this phone saves, kept for the test instead of in the native store. */
    private fun keepPages() {
        val saved = HashMap<String, Pair<Long, String>>()
        val store = object : RustThreadBaselineStore {
            override fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean) = saved["$environmentId:$threadId"]
            override fun saveThreadBaselineJson(environmentId: String, threadId: String, seq: Long, rawPageJson: String, essential: Boolean): Long {
                saved["$environmentId:$threadId"] = seq to rawPageJson
                return seq
            }
        }
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = { store }
    }

    private fun settle() = repeat(12) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50)) }

    private fun botViewModel(live: Live): GoatBotFullViewModel =
        GoatBotFullViewModel(service = live.chat(), queueCalls = goatBotQueueCalls(live.client)).also {
            it.load()
            settle()
        }

    private fun workRow(threadId: String, title: String, state: String) = JSONObject().put("workKey", title.lowercase()).put("threadId", threadId)
        .put("title", title).put("state", state).put("since", "2026-12-23T08:00:00Z")

    private fun workAnswer(vararg rows: JSONObject) = JSONObject().put("botWork", JSONArray(rows.toList())).toString()

    /** The card of a thread the main bot started. */
    private fun card(id: String, title: String, status: String = "running", change: JSONObject.() -> Unit = {}) = JSONObject().put("id", id)
        .put("title", title).put("status", status).put("kind", "user").put("updatedAt", "2026-12-23T08:00:00Z")
        .put("parent", JSONObject().put("threadId", "thr-main")).apply { if (status == "running") put("activeRunId", "run-$id") }.apply(change)

    private fun briefingAnswer(pullRequest: String = "https://github.com/acme/widgets/pull/42"): String {
        fun item(cause: String, kind: String, title: String, source: String) = JSONObject().put("causeKey", cause).put("sourceKind", kind)
            .put("title", title).put("summary", "").put("sourceLabel", source).put("muteSourceId", source).put("whySurfaced", "Because")
        val items = JSONArray()
            .put(item("pr:42", "github", "CI is red", "acme/widgets").put("externalUrl", pullRequest))
            .put(item("slack:1", "slack", "Ana asked about the release", "slack:C42"))
            .put(item("slack:2", "slack", "Bo asked about the budget", "slack:C42"))
        val briefing = JSONObject().put("id", "b1").put("botId", "goat").put("kind", "morning_briefing").put("title", "Three things")
            .put("summary", "").put("status", "unread").put("createdAtMs", 1L).put("items", items)
        return JSONObject().put("proactive", JSONObject().put("briefings", JSONArray().put(briefing)).put("drafts", JSONArray())).toString()
    }

    private fun navigatorWith(vararg names: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry()
        names.forEach { name -> registry.register(name) { Text(name.name) } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    private fun renderChat(live: Live, navigator: GoatNavigator = navigatorWith()): Ui {
        val viewModel = GoatBotFullViewModel(service = live.chat())
        return render {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                val state by viewModel.uiState.collectAsState()
                GoatBotChatScreen(
                    viewModel = viewModel, onBack = {}, onOpenArtifact = null, useAmbientNavigator = true,
                    richContentScope = goatBotRichContentScope(live.client, state.snapshot, navigator, viewModel),
                )
            }
        }
    }

    private val threeBots = listOf("goat" to "GOAT", "scout" to "Scout", "arch" to "Archivist")

    private fun emitBots(live: Live, bots: List<Pair<String, String>> = threeBots) {
        live.emit("""{"type":"cards_reset","subId":"sub-cards"}""")
        for ((id, name) in bots) {
            val bot = JSONObject().put("botId", id).put("role", if (id == "goat") "main" else "member").put("name", name)
                .put("purpose", "").put("sessionThreadId", "thr-$id")
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus"))
            live.emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
        }
        live.emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
    }

    /** The whole app, so the header, its dot and the sheet are wired as on a phone. */
    private fun renderShell(live: Live, bots: List<Pair<String, String>> = threeBots): Ui {
        emitBots(live, bots)
        return render { GoatWorkspaceApp(coreClient = live.client) }
    }

    private fun TestScope.renderBots(live: Live): Ui {
        emitBots(live)
        val state = BotsTabState(live.client, InMemoryFleetKeyValueStore(), CoroutineScope(backgroundScope.coroutineContext + UnconfinedTestDispatcher(testScheduler)), {}, { _, _ -> }, { true })
        // The shell puts the buttons and the field into the header of the tab.
        return render {
            Column {
                BotsTabHeaderTrailing(searchOpen = state.searchOpen, onSearch = botsSearchToggle(live.client, state), onConnectApps = { state.connectAppsOpen = true }) { }
                if (state.searchOpen) BotsInlineSearchRow(state)
                BotsScreen(live.client, state, onOpenPairing = null, onManageMachines = null)
            }
        }
    }

    private suspend fun opened(chat: GoatBotFullService): GoatBotFullSnapshot = (chat.loadSnapshot() as M4CResult.Success).value

    private fun desktopBackups() = JSONArray().put(backup("claude", "claude-sonnet", "high")).put(backup("codex", "gpt-5", "xhigh")).put(backup("gemini", "gemini-pro", null))

    /** One backup as the computer stores it. Another provider carries consent for exactly this selection, options included. */
    private fun backup(provider: String, model: String, effort: String?): JSONObject {
        fun selection() = JSONObject().put("instanceId", provider).put("model", model).apply {
            if (effort != null) put("options", JSONArray().put(JSONObject().put("id", "reasoningEffort").put("value", effort)))
        }
        val entry = JSONObject().put("selection", selection())
        if (provider != "claude") {
            entry.put("consent", JSONObject().put("fromProvider", "claude").put("selection", selection())
                .put("consentedAt", "2026-12-20T09:00:00Z").put("scope", "bot_fallback"))
        }
        return entry
    }

    private fun JSONObject.similarTo(other: JSONObject): Boolean {
        fun plain(value: Any?): Any? = when (value) {
            is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
            is JSONArray -> (0 until value.length()).map { plain(value.get(it)) }
            else -> value
        }
        return plain(this) == plain(other)
    }

    private fun connector(id: String, state: String, health: String = "healthy") = JSONObject()
        .put("id", id).put("displayName", id).put("onboardingState", state).put("health", health).put("enabled", true)
        .put("surfaceHash", "sha-$id").put("spec", JSONObject().put("tierKind", "mcp").put("oauth_supported", true))

    private fun heldAction(id: String, vararg scopes: String) = JSONObject()
        .put("kind", "external_action").put("approvalId", id).put("approvalHash", "hash-$id").put("connectorId", "linear")
        .put("accountId", "work").put("toolName", "create_issue").put("actionClass", "external_send").put("recipientOrTarget", "ENG-42")
        .put("argumentsPreview", "{\"title\":\"Fix bug\"}").put("reason", "external_send").put("allowedScopes", JSONArray(scopes.toList()))
        .put("expiresAtMs", 4_000_000_000_000L)

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    /** The phone's client, its Settings view model and the computer it is paired with. */
    private class Live(val bridge: FakeNativeClientBridge) {
        lateinit var client: LiveGoatCoreClient
        lateinit var viewModel: SettingsSuiteViewModel
        lateinit var socketId: String
        val snapshot = JSONObject()
        var snapshotStatus = 200
        var bots: JSONArray? = JSONArray()
        val refuse = mutableSetOf<String>()
        /** Answers by method; null refuses the request. */
        val answers = mutableMapOf<String, (JSONObject) -> String?>()
        val requests = java.util.concurrent.CopyOnWriteArrayList<Triple<String, String, String?>>()
        val service get() = client.settingsSuite

        fun answer(method: String, path: String, body: String?): Pair<Int, String> {
            requests += Triple(method, path, body)
            return when {
                method == "GET" && path == "/api/connectors/snapshot" -> snapshotStatus to snapshot.toString()
                method == "GET" && path == "/api/connectors/bots" -> bots?.let { 200 to JSONObject().put("bots", it).toString() } ?: (503 to "{}")
                path == "/api/connectors/oauth/login" ->
                    200 to """{"server":"linear","authorizationUrl":"https://linear.app/oauth/authorize?state=st-1"}"""
                method == "POST" && path.startsWith("/api/connectors/") -> 200 to "{}"
                else -> 404 to "{}"
            }
        }

        fun posts(path: String): List<JSONObject> = requests.filter { it.first == "POST" && it.second == path }.map { JSONObject(it.third!!) }
        fun emit(json: String) = bridge.emitInboundFrame(ENV, socketId, json)
        fun sent(method: String): List<JSONObject> = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }
        suspend fun load() = (service.loadSnapshot() as M4CResult.Success).value

        /** The main bot as the computer sends it, with [change] applied to the profile. */
        fun emitBot(change: JSONObject.() -> Unit = {}) {
            val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", "thr-main")
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus")).apply(change)
            emit("""{"type":"cards_reset","subId":"sub-cards"}""")
            emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
            emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
        }

        fun emitMember(tools: JSONObject) {
            val bot = JSONObject().put("botId", "scout").put("role", "member").put("name", "Scout").put("purpose", "").put("sessionThreadId", "thr-scout")
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus")).put("tools", tools)
            emit("""{"type":"cards_reset","subId":"sub-cards"}""")
            emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
            emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
        }

        fun emitToolSupport(supported: Boolean) =
            emit(JSONObject().put("type", "host_status").put("botChannels", true).put("botTools", supported).put("botSkillsDenylist", supported).toString())

        fun channelRequest(op: String): JSONObject = sent("bot_channel").map { it.getJSONObject("request") }.last { it.getString("op") == op }

        fun emitCards(vararg cards: JSONObject) =
            emit(JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put("cards", JSONArray(cards.toList())).toString())

        fun emitRequests(vararg items: JSONObject) =
            emit(JSONObject().put("type", "inbox").put("subId", "sub-inbox").put("items", JSONArray(items.toList())).toString())

        fun emitQuestionLine(threadId: String, seq: Long, requestId: String, text: String, option: String) {
            val line = JSONObject().put("seq", seq).put("type", "request.opened").put("at", "2026-12-23T08:00:00Z").put("requestId", requestId)
                .put("kind", "question").put("summary", text).put("options", JSONArray().put(JSONObject().put("id", "eu").put("label", option)))
            emit(JSONObject().put("type", "thread_event_batch").put("threadId", threadId).put("lines", JSONArray().put(line)).toString())
        }

        fun disconnect() = bridge.emitChange(
            NativeClientChange(
                NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = socketId, connected = false,
                attachmentEpoch = 1L, closeCode = 1006, revision = 2L,
            ),
        )

        /** A run is on, and the computer holds a message until it ends. */
        fun emitQueued(inputId: String, text: String) = emit(
            """{"type":"thread_event_batch","threadId":"thr-main","lines":[
                {"seq":2,"type":"run.started","runId":"run-1","at":"2026-12-23T08:00:00Z"},
                {"seq":3,"type":"input.accepted","inputId":"$inputId","text":"$text","mode":"followup","at":"2026-12-23T08:00:01Z"}]}""",
        )

        fun emitLines(threadId: String, vararg seqs: Long) {
            val lines = seqs.joinToString(",") { seq ->
                """{"seq":$seq,"type":"item.completed","at":"2026-12-23T08:00:00Z","item":{"id":"i$seq","type":"assistant_message","text":"Line $seq"}}"""
            }
            emit("""{"type":"thread_event_batch","threadId":"$threadId","lines":[$lines]}""")
        }

        fun emitUserMessage(threadId: String, seq: Long, text: String) {
            val item = JSONObject().put("id", "u$seq").put("messageId", "in$seq").put("type", "user_message").put("text", text)
            val line = JSONObject().put("seq", seq).put("type", "item.completed").put("at", "2026-12-23T08:00:00Z").put("item", item)
            emit(JSONObject().put("type", "thread_event_batch").put("threadId", threadId).put("lines", JSONArray().put(line)).toString())
        }

        fun emitReply(threadId: String, seq: Long, text: String) {
            val item = JSONObject().put("id", "a$seq").put("type", "assistant_message").put("text", text)
            val line = JSONObject().put("seq", seq).put("type", "item.completed").put("at", "2026-12-23T08:00:00Z").put("item", item)
            emit(JSONObject().put("type", "thread_event_batch").put("threadId", threadId).put("lines", JSONArray().put(line)).toString())
        }

        fun emitProjects() = emit(
            """{"type":"projects","projects":[{"id":"proj-widgets","title":"Widgets","workspaceRoot":"/work/widgets",
                "repositoryIdentity":{"canonicalKey":"github.com/acme/widgets"}}]}""",
        )

        fun chat(): GoatBotFullService = client.goatBotFull(null, ENV)

        fun emitMainBot(fastRouting: JSONObject?) {
            val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("sessionThreadId", "thr-main")
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus"))
            if (fastRouting != null) bot.put("fastRouting", fastRouting)
            emit("""{"type":"cards_reset","subId":"sub-cards"}""")
            emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
            emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
        }
    }

    private fun TestScope.attachLive(vararg scopes: String = arrayOf("orchestration:read", "orchestration:operate", "settings:write")): Live {
        val live = Live(FakeNativeClientBridge())
        val context = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-dev-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        live.bridge.rpcResponder = { rpc ->
            val answer = live.answers[rpc.method]
            val body = if (answer == null) "{}" else answer(JSONObject(rpc.paramsJson))
            if (rpc.method in live.refuse || body == null) false to "refused by the computer" else true to body
        }
        live.client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = live.bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), applicationContext = context,
            penHttpExecute = { request, bytes ->
                val (status, body) = live.answer(request.optString("method", "GET"), request.optString("path"), bytes?.toString(Charsets.UTF_8))
                request.optString("sinkPath").takeIf { it.isNotBlank() }?.let { File(it).writeText(body) }
                JSONObject().put("status", status).put("body", body).put("bytesWritten", body.toByteArray().size.toLong())
            },
        )
        runCurrent()
        live.viewModel = SettingsSuiteViewModelHolder().forClient(live.client, context)
        live.socketId = live.bridge.openedManagedSockets.last().second.socketId
        live.bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = live.socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        live.emit(
            JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-local-01")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(scopes.toList())).toString(),
        )
        runCurrent()
        return live
    }

    private fun render(content: @Composable () -> Unit): Ui {
        openUi?.close()
        return Ui(content).also { openUi = it }
    }

    private fun renderPage(live: Live, route: SettingsRoute): Ui =
        render { SettingsSubScreen(viewModel = live.viewModel, route = route, actions = SettingsActions({ true }, {}, {})) }

    /** One page with its own recomposer: Compose's shared one stays bound to the first Robolectric test's looper. */
    private class Ui(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frameClock = BroadcastFrameClock()
        private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
        private val recomposer = Recomposer(uiContext)
        private val recomposeJob = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        fun pause() { controller.pause(); settle() }
        fun resume() { controller.resume(); settle() }

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            frameNanos += 50_000_000L
            frameClock.sendFrame(frameNanos)
            roots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        fun await(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!ready()) {
                if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${texts()}")
                Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
                settle()
            }
        }

        private fun roots(): List<ViewRootForTest> = buildList {
            fun walk(v: android.view.View) {
                if (v is ViewRootForTest) add(v)
                if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            android.view.inspector.WindowInspector.getGlobalWindowViews().forEach(::walk)
        }

        private fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

        private fun textsOf(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        private fun clickable(label: String) =
            nodes().filter { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null }

        private fun SemanticsNode.enabled() = config.getOrNull(SemanticsProperties.Disabled) == null

        fun texts(): List<String> = nodes().flatMap(::textsOf)
        fun has(text: String): Boolean = texts().any { it.contains(text) }
        fun isEnabled(label: String): Boolean = clickable(label).any { it.enabled() }
        fun enabledCount(label: String): Int = clickable(label).count { it.enabled() }
        fun isSelected(label: String): Boolean = nodes().any { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.Selected) == true }
        fun switchState(label: String): Boolean? = nodes().lastOrNull { node ->
            textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.ToggleableState) != null
        }?.config?.getOrNull(SemanticsProperties.ToggleableState)?.let { it == ToggleableState.On }

        fun click(label: String) = clickEnabled(label)

        private fun customActions() = nodes().flatMap { it.config.getOrNull(SemanticsActions.CustomActions).orEmpty() }

        fun actions(): List<String> = customActions().map { it.label }

        fun act(label: String) {
            val action = customActions().lastOrNull { it.label == label } ?: throw AssertionError("No action '$label' in ${actions()}")
            action.action()
            settle()
        }

        /** Opens the link that reads [label] inside a text. */
        fun openLink(label: String) {
            for (text in nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }) {
                val link = text.getLinkAnnotations(0, text.length).firstOrNull { text.substring(it.start, it.end).endsWith(label) }?.item ?: continue
                requireNotNull(link.linkInteractionListener).onClick(link)
                settle()
                return
            }
            throw AssertionError("No link '$label' in ${texts()}")
        }

        fun longClick(label: String) {
            val target = nodes().lastOrNull { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnLongClick) != null }
                ?: throw AssertionError("Nothing to hold named '$label' in ${texts()}")
            target.config[SemanticsActions.OnLongClick].action?.invoke()
            settle()
        }

        /** Lazy lists compose only what is near the screen, so this moves on until [label] exists. */
        fun scrollTo(label: String) {
            repeat(40) { index ->
                if (texts().any { it == label }) return
                nodes().firstNotNullOfOrNull { it.config.getOrNull(SemanticsActions.ScrollToIndex)?.action }?.let { runCatching { it(index) } }
                settle()
            }
            throw AssertionError("No '$label' after scrolling; saw ${texts()}")
        }

        fun fieldExists(label: String): Boolean =
            nodes().any { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.SetText) != null }

        fun type(fieldLabel: String, text: String) {
            val field = nodes().lastOrNull { node -> textsOf(node).any { it == fieldLabel } && node.config.getOrNull(SemanticsActions.SetText) != null }
                ?: throw AssertionError("No '$fieldLabel' field in ${texts()}")
            field.config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
            settle()
        }

        fun clickEnabled(label: String, index: Int = 0) {
            val target = clickable(label).filter { it.enabled() }.getOrNull(index) ?: throw AssertionError("No enabled '$label' in ${texts()}")
            target.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }

        fun close() {
            view.disposeComposition()
            shadowOf(Looper.getMainLooper()).idle()
            recomposer.cancel()
            recomposeJob.cancel()
            controller.pause().stop().destroy()
        }
    }

    private companion object {
        const val ENV = "env-b25-a6"
        const val FAST_REPLIES = "Fast replies"
    }
}
