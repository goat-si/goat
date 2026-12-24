package si.goat.mobile

import android.app.Application
import android.content.Context
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.MainScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.inbox.InboxActionState
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestBody
import si.goat.mobile.features.pairing.flow.FirstConnectionHero
import si.goat.mobile.features.pairing.flow.GreetingSize
import si.goat.mobile.features.pairing.flow.PairingRouteUiState
import si.goat.mobile.features.pairing.flow.pairingScreenCopy
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.memory.memoryDateLabel
import si.goat.mobile.features.settings.secretproviders.ProviderTestResult
import si.goat.mobile.features.settings.secretproviders.ProviderUse
import si.goat.mobile.features.settings.secretproviders.ProviderUseKind
import si.goat.mobile.features.settings.secretproviders.ProvidersProblem
import si.goat.mobile.features.settings.secretproviders.SecretProvidersText
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.detail.ModelPickerAccountMenu
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ModelPickerState
import si.goat.mobile.features.threads.detail.PickerModelStage
import si.goat.mobile.features.threads.detail.ThreadPendingResendRequest
import si.goat.mobile.features.threads.detail.ThreadUnconfirmedResendBanner
import si.goat.mobile.features.threads.detail.noReasoningText
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2RowVariant
import si.goat.mobile.features.threads.list.ThreadRowActionContext
import si.goat.mobile.features.threads.list.ThreadRowActionResolver
import si.goat.mobile.features.threads.list.ThreadRowContextMenu
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.HomeMachineFilterMenu
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** AND-B30-L1: the English and the wrong words that were seen on a Korean phone. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "ko-rKR")
class Beta30KoreanCopyTest {

    private fun shown(content: @Composable () -> Unit, check: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen { GoatNativeTheme { content() } }
        try { screen.check() } finally { screen.close() }
    }

    @Test
    fun theMachineMenuSpeaksKorean() {
        val host = HostConnectionSummary("1", "mini", ConnectionRouteKind.entries.first(), "", isActive = true, isOnline = false)
        shown({ HomeMachineFilterMenu(true, listOf(host), null, {}, {}, {}) }) {
            assertTrue(texts().toString(), has("새 기기 연결") && has("오프라인"))
            assertFalse(texts().toString(), has("Pair a machine") || has("Offline"))
        }
    }

    /** The first computer has a greeting in place of the header, and both say the title. */
    @Test
    fun everyPairingTitleHasKoreanWords() {
        val titles = mapOf(
            ConnectHubIntent.HUB to "새 기기 연결", ConnectHubIntent.CHANGE_HUB to "기기 변경",
            ConnectHubIntent.ADD_SERVER to "다른 기기 연결", ConnectHubIntent.ADD_ROUTE to "경로 추가",
        )
        assertEquals(ConnectHubIntent.entries.toSet(), titles.keys)
        for ((intent, title) in titles) {
            val copy = pairingScreenCopy(intent)
            shown({ FirstConnectionHero(PairingRouteUiState(intent = intent, copy = copy), isUsingPage = false, size = GreetingSize.entries.first()) }) {
                assertTrue("$title in ${texts()}", has(title))
            }
            shown({ Text(appCopy()(copy.scanHint)) }) { assertTrue(texts().single(), texts().single().any { it in '가'..'힣' }) }
        }
    }

    @Test
    fun anUnconfirmedMessageIsDroppedInKorean() {
        val sentence = "Run run-10 may not have reached the engine. Resend or drop it."
        val request = ThreadPendingResendRequest("resend:run-10", "run-10", sentence)
        shown({ ThreadUnconfirmedResendBanner(request, canOperateThread = true, responding = false, onResend = {}, onDrop = {}) }) {
            assertTrue(texts().toString(), has("버리기") && has("다시 보내기"))
            assertFalse(texts().toString(), texts().any { "물방울" in it || "Drop" in it || "reached" in it })
        }
        val item = InboxQueueItem(
            "1", InboxQueueKind.DECISION, "env", "mini", "Build", sentence, environmentId = "env", requestId = "resend:run-10", threadId = "t",
            detail = sentence + "\n\n> Drop the table", canOperate = true,
            decisionOptions = listOf(InboxDecisionOption("resend", "Resend"), InboxDecisionOption("dropped", "Drop")),
        )
        shown({ WithNavigator { InboxRequestBody(item, false, InboxQueueViewModel(PreviewGoatCoreClient(), MainScope()), InboxActionState(), onApprove = {}, onOpenThread = null) } }) {
            assertTrue(texts().toString(), has("버리기") && has("다시 보내기"))
            assertFalse(texts().toString(), has("Drop") || has("Resend") || has(sentence))
        }
        val asked = item.copy(title = "Which one?", detail = null, decisionOptions = listOf(InboxDecisionOption("a", "Drop"), InboxDecisionOption("b", "Keep")))
        shown({ WithNavigator { InboxRequestBody(asked, false, InboxQueueViewModel(PreviewGoatCoreClient(), MainScope()), InboxActionState(), onApprove = {}, onOpenThread = null) } }) {
            assertTrue("the words of an agent stay", has("Drop") && has("Keep"))
        }
    }

    /** The menu is built outside a composable, with English titles, and translated when it is drawn. */
    @Test
    fun theThreadMenuSpeaksKorean() {
        val thread = ThreadSummary(
            id = "t1", title = "Ship it", projectName = "goat", environmentName = "Mac", updatedRelativeLabel = "5m", isRunning = false,
            isPinned = false, unreadCount = 0, environmentId = "env-1", updatedEpochMs = 1_700_000_000_000L,
        )
        val entries = ThreadRowActionResolver.resolveMenu(menuContext(thread))
        assertTrue(entries.map { it.title }.toString(), entries.map { it.title }.containsAll(listOf("Pin", "Mark unread", "Archive", "Auto-settle behavior")))
        shown({ ThreadRowContextMenu(true, entries, {}, {}) }) {
            for (word in listOf("고정", "읽지 않음으로 표시", "보관", "자동 정리 방식")) assertTrue("$word in ${texts()}", has(word))
            assertEquals("no English row", emptyList<String>(), texts().filter { row -> row.none { it in '가'..'힣' } })
            click("자동 정리 방식")
            assertTrue(texts().toString(), has("설정 따르기") && has("안 함"))
        }
    }

    @Test
    fun theAccountsPageOf1PasswordIsWholeInKorean() {
        val text = SecretProvidersText(ApplicationProvider.getApplicationContext<Context>().resources)
        val words = listOf(text.title, text.manage, text.intro, text.add, text.idField, text.usedBy, text.empty("mini"), text.removeTitle("work")) +
            ProviderTestResult.entries.map(text::result) + ProvidersProblem.entries.map { text.problem(it, "mini") }
        words.forEach { assertTrue(it, it.any { char -> char in '가'..'힣' }) }
        val use = listOf(ProviderUse(ProviderUseKind.PROJECT, "Shop"), ProviderUse(ProviderUseKind.MCP_SERVER, "files"))
        assertTrue(text.removeMessage(use), "프로젝트 · Shop\nMCP 서버 · files\n\n" in text.removeMessage(use))
    }

    @Test
    fun aMemoryThatWasNeverUpdatedIsNotCalledUnkept() {
        shown({ Text(memoryDateLabel(null)) }) { assertEquals(listOf("없음"), texts()) }
        shown({ Text(localizedSettingsText("Never")) }) { assertEquals("episodes that are never deleted", listOf("삭제하지 않음"), texts()) }
    }

    @Test
    fun theAccountMenuKeepsTheNamesOfTheAccounts() {
        val models = listOf("codex" to "Codex", "work" to "Archive").map { (id, name) ->
            ComposerModelOption("sol", "Sol", name, emptyList(), emptyList(), providerInstanceId = id, providerDriver = "codex", providerHasSiblings = true)
        }
        shown({ ModelPickerAccountMenu(models, models.last(), onSelectAccount = {}) }) {
            assertEquals(listOf("Archive"), texts())
            click("Archive")
            assertEquals(listOf("Archive", "Codex", "Archive"), texts())
        }
    }

    /** "Open {0}" is a phrase of the app, so a model of that name must not meet it. */
    @Test
    fun aModelCalledOpenKeepsItsName() {
        val picker = ModelPickerState.open(ComposerSelection(modelId = "m", modelLabel = "Open Mixtral 8x22B"))
        shown({ Text(noReasoningText(picker, null)) }) { assertEquals(listOf("Open Mixtral 8x22B에는 선택할 수 있는 추론 수준이 없어요."), texts()) }
        shown({ Text(noReasoningText(ModelPickerState.open(ComposerSelection()), null)) }) { assertEquals(listOf("추론 수준을 정하려면 모델을 선택하세요."), texts()) }
    }

    @Test
    fun theModelPickerSpeaksKorean() {
        val models = listOf(ComposerModelOption("opus", "Opus", "Claude", listOf("High"), emptyList(), providerInstanceId = "claudeAgent", providerDriver = "claudeAgent"))
        fun stage(state: ModelPickerState): @Composable () -> Unit = {
            PickerModelStage(
                models = models, picker = state, onSelectTab = {}, onSelectAccount = {}, onQueryChange = {}, onBack = {}, onChoose = {}, onEffort = {}, onMode = {},
                onRuntimeMode = {}, onTogglePersistent = {}, onToggleShowLegacy = {}, onToggleManageHidden = {}, onToggleHidden = {}, onToggleFavorite = {},
            )
        }
        val open = ModelPickerState.open(ComposerSelection(modelId = "opus", modelLabel = "Opus", providerInstanceId = "claudeAgent")).openModelList()
        shown(stage(open)) {
            for (text in listOf("모델 및 추론", "Claude 모델 검색", "즐겨찾기", "모델 필터링")) assertTrue("$text in ${texts()}", has(text))
            click("모델 필터링")
            assertTrue(texts().toString(), has("모델 필터") && has("숨겨진 모델 관리"))
        }
        shown(stage(open.selectTab(ModelPickerProviderTab.Favorites))) {
            assertTrue(texts().toString(), has("전체 모델 검색") && has("즐겨찾는 모델 없음"))
        }
    }

    @Composable
    private fun WithNavigator(content: @Composable () -> Unit) =
        CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()), content = content)

    private fun menuContext(thread: ThreadSummary) = ThreadRowActionContext(
        entry = ThreadListV2Entry.ThreadRow(
            thread = thread, variant = ThreadListV2RowVariant.CARD, status = ThreadListStatus.READY, statusWord = null, workingDurationLabel = null,
            isUnread = false, isWoke = false, isPinned = false, isSnoozed = false, snoozeWakeLabel = null, timeLabel = "5m", depth = 0,
            providerId = "claude", providerHistory = emptyList(), folderAndOriginLabel = "goat", hasProject = true, lastError = null,
            searchExcerpt = null, showWorktreeGlyph = false, prControl = null, machineLabel = null, hasQueuedMessages = false, showTrailingDivider = false,
        ),
        metadata = ThreadListItemMetadata("t1", "env-1", canMarkUnread = true, titleRegenerationSupported = true, canTurnIntoProject = true),
        availableCalls = ThreadListActionCall.entries.toSet(),
        snoozePresets = emptyList(),
        workingShelfEnabled = true,
    )
}
