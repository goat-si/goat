package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.Composable
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotApprovalCard
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotProposalCard
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.threads.agents.BackgroundTask
import si.goat.mobile.features.threads.agents.CapsuleStopPolicy
import si.goat.mobile.features.threads.agents.RunStopState
import si.goat.mobile.features.threads.agents.SubagentFloatingCapsule
import si.goat.mobile.features.threads.agents.localizedStopMessage
import si.goat.mobile.features.threads.detail.ChildThreadRequest
import si.goat.mobile.features.threads.detail.ThreadChildApprovals
import si.goat.mobile.features.threads.detail.WorktreePreparingHeader
import si.goat.mobile.features.threads.detail.WorktreeSetupCard
import si.goat.mobile.features.threads.detail.WorktreeSetupPhase
import si.goat.mobile.features.threads.detail.WorktreeSetupSnapshot
import si.goat.mobile.features.threads.detail.WorktreeSetupStage
import si.goat.mobile.features.threads.detail.WorktreeSetupStageId
import si.goat.mobile.features.threads.detail.WorktreeSetupStageStatus

/**
 * The thread, agent and approval texts of the 2026-12-26 copy audit, seen on a Korean phone. Before the audit these screens
 * spoke English in every language.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "ko-rKR")
class L10nAuditKoreanScreensTest {

    private fun shown(content: @Composable () -> Unit, check: Beta25TestScreen.() -> Unit) {
        val screen = Beta25TestScreen { GoatNativeTheme { content() } }
        try { screen.check() } finally { screen.close() }
    }

    private fun Beta25TestScreen.speaks(korean: List<String>, english: List<String>) {
        val seen = texts().toString()
        korean.forEach { assertTrue("$it in $seen", has(it)) }
        english.forEach { assertFalse("$it in $seen", has(it)) }
    }

    @Test
    fun theWorktreeSetupSpeaksKorean() {
        val failed = WorktreeSetupSnapshot(
            threadId = "t1", phase = WorktreeSetupPhase.FAILED, startedAtMs = 1_000L, endedAtMs = 4_000L, branch = "feat/x",
            baseRef = "goat2", worktreePath = "/wt/x", setupScript = null,
            stages = listOf(
                WorktreeSetupStage(WorktreeSetupStageId.FETCH, WorktreeSetupStageStatus.DONE),
                WorktreeSetupStage(WorktreeSetupStageId.CHECKOUT, WorktreeSetupStageStatus.FAILED, detail = "dirty"),
            ),
            error = "checkout failed", sequence = 2,
        )
        shown({ WorktreeSetupCard(failed, turnStarted = false, detailsOpen = false, foldAvailable = false, onOpenDetails = {}, onCancel = {}, onWorkLocally = null) }) {
            speaks(
                korean = listOf("워크트리 준비에 실패했어요", "세부 정보", "기준 브랜치 가져오기", "파일 체크아웃"),
                english = listOf("Worktree setup failed", "Details", "Fetch base branch", "Check out files"),
            )
            // The words of the computer stay as they came.
            assertTrue(has("dirty"))
        }
        shown({ WorktreePreparingHeader() }) {
            speaks(korean = listOf("워크트리 준비 중…", "준비 스크립트 실행"), english = listOf("Setting up worktree…", "Run setup script"))
        }
    }

    @Test
    fun theCapsuleSpeaksKorean() {
        val tasks = listOf(
            BackgroundTask("b1", "background task", "background_task", childThreadId = null),
            BackgroundTask("c1", "command", "command", childThreadId = null),
            BackgroundTask("c2", "command", "command", childThreadId = null),
        )
        val stuck = RunStopState(runId = "run-1", unresponsive = true, forceStopSupported = true)
        shown({ SubagentFloatingCapsule(null, CapsuleStopPolicy.statusLabel(null, tasks), CapsuleStopPolicy.resolve(null, tasks, false, true), {}, {}) }) {
            speaks(
                korean = listOf("명령 2개, 백그라운드 작업 1개 실행 중", "중지"),
                english = listOf("Running 2 commands and 1 background task", "Stop"),
            )
        }
        shown({ SubagentFloatingCapsule(null, CapsuleStopPolicy.statusLabel(stuck, emptyList()), CapsuleStopPolicy.resolve(stuck, emptyList(), false, true), {}, {}) }) {
            speaks(korean = listOf("중지에 응답하지 않음", "강제 중지"), english = listOf("Not responding to Stop", "Force stop"))
        }
        shown({ SubagentFloatingCapsule(null, CapsuleStopPolicy.workingLabel(0, 12_000), null, {}, {}) }) {
            speaks(korean = listOf("작업 중 12s"), english = listOf("Working 12s"))
        }
    }

    /** Review round 1, P2: the reason the computer gave for one failed Stop is never rewritten. */
    @Test
    fun aFailedStopKeepsTheWordsOfTheComputer() {
        val resources = ApplicationProvider.getApplicationContext<Application>().resources
        val copy = CopyTranslator.table(resources, R.array.l10n_capsule_stop_source, R.array.l10n_capsule_stop_text)
        for (reason in listOf("this thread: access denied", "lint; this thread", "Error: x; y", "404 Not Found")) {
            assertEquals(reason, localizedStopMessage(copy, reason))
        }
        assertEquals("다시 시도하세요.", localizedStopMessage(copy, "Try again."))
        assertEquals(
            "3개 중 1개를 중지했어요. 중지하지 못함: test: boom; 이 스레드",
            localizedStopMessage(copy, CapsuleStopPolicy.stopFailureSummary(listOf(
                si.goat.mobile.features.threads.agents.StopOutcome("c1", "lint", success = true),
                si.goat.mobile.features.threads.agents.StopOutcome("c2", "test", false, "boom"),
                si.goat.mobile.features.threads.agents.StopOutcome("p", "this thread", false),
            ))!!),
        )
    }

    @Test
    fun theRequestsOfASubagentSpeakKorean() {
        val ref = InboxRequestRef("item-1", "m1", "env-1", "child-1", "req-1")
        val waiting = ChildThreadRequest(ref, "env-1::child-1", "Release worker", "Which branch?", approval = null, canOperate = true)
        shown({ ThreadChildApprovals(listOf(waiting), onRespond = { _, _ -> }, onOpenWorker = {}) }) {
            speaks(
                korean = listOf("내 응답을 기다리는 중: Release worker", "작업자 열기"),
                english = listOf("Waiting on you: Release worker", "Open worker"),
            )
        }
    }

    @Test
    fun theApprovalAndProposalCardsOfABotSpeakKorean() {
        val request = GoatBotApprovalRequest(requestId = "apr-1", kind = GoatBotApprovalKind.COMMAND, detail = "rm -rf build")
        val entry = GoatBotEntry.Approval("apr-1", 0L, request)
        shown({ GoatBotApprovalCard(entry, respondingApprovalId = null, closed = false, onRespond = {}) }) {
            speaks(
                korean = listOf("승인 필요", "명령 실행", "한 번 허용", "거절", "rm -rf build"),
                english = listOf("Approval needed", "Run a command", "Allow once", "Decline"),
            )
        }
        shown({ GoatBotApprovalCard(entry, respondingApprovalId = null, closed = true, onRespond = {}) }) {
            speaks(korean = listOf("이 요청은 더 이상 열려 있지 않아요"), english = listOf("This request is no longer open"))
        }
        val proposal = GoatBotProposal("p1", "Release bot", null, "Ships the release", "Run the release", GoatBotProposalStatus.PENDING, Long.MAX_VALUE)
        shown({ GoatBotProposalCard(proposal, settled = null, saving = false, nowMillis = 0L, onResolve = {}) }) {
            speaks(korean = listOf("지침", "수락"), english = listOf("Instructions", "Accept"))
        }
        shown({ GoatBotProposalCard(proposal, settled = GoatBotProposalStatus.ACCEPTED, saving = false, nowMillis = 0L, onResolve = {}) }) {
            speaks(korean = listOf("수락됨"), english = listOf("Accepted"))
        }
    }
}
