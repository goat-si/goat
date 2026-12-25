package si.goat.mobile

import android.app.Application
import android.content.Context
import android.content.res.Configuration
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotPeekActivityItem
import si.goat.mobile.features.bots.chat.GoatBotPeekStep
import si.goat.mobile.features.bots.chat.GoatBotPeekStepKind
import si.goat.mobile.features.bots.chat.GoatBotSuggestionKind
import si.goat.mobile.features.bots.chat.GoatBotSuggestionRow
import si.goat.mobile.features.bots.chat.GoatBotSuggestionSection
import si.goat.mobile.features.bots.chat.GoatBotTriggerPopover
import si.goat.mobile.features.bots.generatedBotName
import si.goat.mobile.features.settings.SettingsChecklistStep
import si.goat.mobile.features.settings.SettingsTextCatalog
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedToolAction
import si.goat.mobile.features.threads.detail.ActiveTriggerQuery
import si.goat.mobile.features.threads.detail.ThreadComposerPopover
import si.goat.mobile.features.threads.detail.ThreadQueueStrip
import si.goat.mobile.features.threads.detail.ThreadRunFoldRow
import si.goat.mobile.features.threads.detail.ThreadSessionStatusSnapshot
import si.goat.mobile.features.threads.detail.ThreadStatusSheet
import si.goat.mobile.features.threads.detail.ThreadThinkingRow
import si.goat.mobile.features.threads.detail.ThreadWorkingRow
import si.goat.mobile.features.threads.detail.buildComposerPopoverState
import si.goat.mobile.features.threads.detail.summarizeThreadWork
import si.goat.mobile.features.threads.detail.threadWorkSummary

/** AND-B31-L1: the work log, the queue, the status sheet and the composer menus speak the phone's language. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class Beta31LocalizationTest {
    private fun inLanguage(tag: String, content: @Composable () -> Unit, check: Beta25TestScreen.() -> Unit) {
        RuntimeEnvironment.setQualifiers("+$tag")
        val screen = Beta25TestScreen { GoatNativeTheme { content() } }
        try { screen.check() } finally { screen.close() }
    }

    private fun work(id: String, action: ThreadFeedToolAction, vararg files: String) = ThreadFeedActivity(
        id = id, createdAt = 0L, runId = "r", kind = ThreadFeedItemKind.DYNAMIC_TOOL, lifecycle = ThreadFeedLifecycle.COMPLETED, action = action, label = id,
        changedFiles = files.toList(),
    )

    private val summary = summarizeThreadWork(
        listOf(work("1", ThreadFeedToolAction.EDIT, "a", "b"), work("2", ThreadFeedToolAction.COMMAND), work("3", ThreadFeedToolAction.SEARCH)),
    )

    @Test
    fun theWorkLogSpeaksKorean() = inLanguage("ko", {
        Column {
            ThreadRunFoldRow(label = "Worked for 1m 12s", expanded = false, lineCounts = null, onToggle = {})
            Text(threadWorkSummary(summary.summary, summary.parts))
            ThreadThinkingRow("Waiting on 2 subagents")
            ThreadWorkingRow(startedAt = 0L, nowProvider = { 4_000L })
        }
    }) {
        assertEquals(listOf("1m 12s 동안 작업함", "파일 2개 변경, 명령 1개 실행, 웹 1회 검색", "서브에이전트 2개를 기다리는 중", "작업 중 4.0s"), texts())
    }

    @Test
    fun aHeadingWithADurationAndStepsIsWhollyTranslated() {
        val fold = GoatBotPeekActivityItem.WorkFold(
            key = "f", isRunning = false, durationLabel = "12s", completedSteps = List(3) { GoatBotPeekStep("s$it", GoatBotPeekStepKind.READ, "Step") },
        )
        assertEquals("Worked for 12s · 3 steps", fold.headingLabel())
        inLanguage("ko", { Text(fold.headingLabel(threadCopy())) }) { assertEquals(listOf("12s 동안 작업함 · 3단계"), texts()) }
        inLanguage("de", { Text(fold.copy(isRunning = true).headingLabel(threadCopy())) }) { assertEquals(listOf("Arbeitet seit 12s · 3 Schritte"), texts()) }
    }

    @Test
    fun noLanguageKeepsTheEnglishWorkSummary() {
        inLanguage("en", { Text(threadWorkSummary(summary.summary, summary.parts)) }) {
            assertEquals(listOf("Changed 2 files, ran 1 command, and searched the web 1 time"), texts())
        }
        for (tag in LANGUAGES) inLanguage(tag, {
            Column {
                Text(threadWorkSummary(summary.summary, summary.parts))
                ThreadRunFoldRow(label = "Worked for 12s", expanded = false, lineCounts = null, onToggle = {})
            }
        }) {
            val (work, fold) = texts()
            assertTrue("$tag: $work", "2" in work && work.split(", ").size == 3 && "Changed" !in work && work.first().let { !it.isLetter() || !it.isLowerCase() })
            assertTrue("$tag: $fold", "12s" in fold && "Worked" !in fold)
        }
    }

    @Test
    fun aPartThatWasLeftOutIsCounted() {
        val five = summarizeThreadWork(
            listOf(
                work("1", ThreadFeedToolAction.EDIT, "a"), work("2", ThreadFeedToolAction.COMMAND), work("3", ThreadFeedToolAction.SEARCH), work("4", ThreadFeedToolAction.BROWSER),
                work("5", ThreadFeedToolAction.READ, "a"), work("6", ThreadFeedToolAction.LIST),
            ),
        )
        inLanguage("ko", { Text(threadWorkSummary(five.summary, five.parts)) }) {
            assertEquals(five.summary, listOf("파일 1개 변경, 명령 1개 실행, 웹 1회 검색, 다른 작업 3개"), texts())
        }
        val explored = summarizeThreadWork(listOf(work("5", ThreadFeedToolAction.READ, "a", "b"), work("6", ThreadFeedToolAction.LIST), work("7", ThreadFeedToolAction.CODE_SEARCH)))
        assertEquals("Explored 2 files, 1 search, 1 list", explored.summary)
        inLanguage("ko", { Text(threadWorkSummary(explored.summary, explored.parts)) }) {
            assertEquals(listOf("파일 2개 읽음, 코드 1회 검색, 파일 목록 1회 확인"), texts())
        }
    }

    private fun queued(id: String) = OutboxMessageItem(id = id, threadId = "e::t", text = "안녕", status = OutboxStatus.QUEUED)

    @Test
    fun theQueueIsCountedInEveryLanguage() {
        for (tag in LANGUAGES) inLanguage(tag, {
            ThreadQueueStrip(listOf(queued("q1")), initialExpanded = true, onEdit = { _, _ -> }, onMoveUp = {}, onMoveDown = {}, onPromoteToSteer = {}, onCancel = {})
        }) {
            assertFalse("$tag: ${texts()}", texts().any { "queued" in it } || has("Remove queued message") || has("Edit queued message"))
            assertTrue("$tag: ${texts()}", texts().any { "1" in it })
        }
        inLanguage("ko", { status("1 queued", machine = "mini (offline)", workspace = "goat") }) {
            for (text in listOf("세션 상태", "대기열 1개", "mini (오프라인)", "goat", "작업 공간")) assertTrue("$text in ${texts()}", has(text))
            assertFalse(texts().toString(), texts().any { "queued" in it || it == "Session status" })
        }
    }

    @Test
    fun namesOnTheStatusSheetAreNotTranslated() = inLanguage("ko", { status("No context usage yet", machine = "Computer", workspace = "Browser") }) {
        assertTrue(texts().toString(), has("Computer") && has("Browser"))
    }

    @Composable
    private fun status(context: String, machine: String, workspace: String) = ThreadStatusSheet(
        snapshot = ThreadSessionStatusSnapshot(providerModel = "Codex · GPT-6 Sol", machine = machine, workspace = workspace, contextUsage = context), onDismiss = {},
    )

    @Test
    fun theComposerMenusDescribeTheirCommandsInKorean() {
        fun menu(trigger: SuggestionTrigger, query: String = "") = checkNotNull(
            buildComposerPopoverState(ActiveTriggerQuery(trigger, 0, query), emptyList(), hasBoard = true, offersFork = true, offersPlanMode = true),
        )
        inLanguage("ko", { ThreadComposerPopover(menu(SuggestionTrigger.SLASH), onSelect = {}, onDismiss = {}) }) {
            for (text in listOf("/model", "모델 변경", "세션 상태 보기", "보드 열기", "플랜 모드로 전환", "곁가지 질문하기", "이 스레드 포크", "컨텍스트를 지우고 새 세션 시작")) {
                assertTrue("$text in ${texts()}", has(text))
            }
        }
        inLanguage("ko", { ThreadComposerPopover(menu(SuggestionTrigger.MENTION), onSelect = {}, onDismiss = {}) }) {
            for (text in listOf("컴퓨터", "브라우저", "휴대폰", "이번 턴에 내장 브라우저 사용")) assertTrue("$text in ${texts()}", has(text))
            assertTrue("TalkBack reads the row in Korean", has("브라우저, 이번 턴에 내장 브라우저 사용"))
        }
        inLanguage("ko", { ThreadComposerPopover(menu(SuggestionTrigger.SLASH, "zzz"), onSelect = {}, onDismiss = {}) }) {
            assertTrue(texts().toString(), has("“/zzz”와(과) 일치하는 명령이나 스킬이 없어요."))
        }
        val rows = listOf(
            GoatBotSuggestionRow(id = "command:clear", kind = GoatBotSuggestionKind.COMMAND, title = "/clear", description = "Clear context and start a fresh session"),
            GoatBotSuggestionRow(id = "bot:ada", kind = GoatBotSuggestionKind.BOT, title = "Ada", description = "Working for the design team"),
            GoatBotSuggestionRow(id = "thread:e:t", kind = GoatBotSuggestionKind.THREAD, title = "Working", description = "Thread · mini"),
            GoatBotSuggestionRow(id = "machine:e", kind = GoatBotSuggestionKind.MACHINE, title = "Offline", description = "Machine"),
        )
        inLanguage("ko", { GoatBotTriggerPopover(listOf(GoatBotSuggestionSection("Commands", rows)), onSelect = {}, onDismiss = {}) }) {
            assertTrue(texts().toString(), has("컨텍스트를 지우고 새 세션 시작") && has("스레드 · mini"))
            assertTrue("a thread keeps its title", has("Working"))
            assertTrue("a machine is called one in Korean: ${texts()}", has("기기") && !has("Machine"))
            assertTrue("a machine keeps its name", has("Offline"))
            assertTrue("what a person wrote stays", has("Working for the design team"))
        }
    }

    @Test
    fun aNewBotIsNamedInTheLanguageOfThePhone() {
        assertEquals("새 봇", generatedBotName(listOf("Ada"), "새 봇"))
        assertEquals("새 봇 2", generatedBotName(listOf("새 봇"), "새 봇"))
        assertEquals("New bot 2", generatedBotName(listOf("New bot")))
    }

    /** These were right before; a new English text must not slip in. */
    @Test
    fun theSetupListAndTheMachinePageAreTranslated() {
        val texts = SettingsChecklistStep.entries.drop(3).flatMap { listOf(it.title, it.description) } + listOf(
            "Environment", "Loading environment\u2026", "This environment is no longer saved on this device.", "Host controls", "New threads", "Source control",
            "Agent behavior & skills", "Maintenance", "Connected", "Offline", "Off", "Allowed", "Not granted", "Unknown", "Update GOAT on this machine.",
            "Connect this environment to manage it.", "This connection does not have permission to manage the environment.", "Set as main computer", "Memory",
        )
        val base = ApplicationProvider.getApplicationContext<Context>()
        for (text in texts) {
            val id = SettingsTextCatalog.exact(text)
            assertNotNull(text, id)
            val korean = base.createConfigurationContext(Configuration(base.resources.configuration).apply { setLocale(Locale.KOREAN) }).getString(checkNotNull(id))
            assertTrue("$text: $korean", korean.any { it in '가'..'힣' })
        }
    }

    private companion object {
        val LANGUAGES = listOf("ko", "ja", "zh", "es", "fr", "de", "pt-rBR", "ru")
    }
}
