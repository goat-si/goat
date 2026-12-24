package si.goat.mobile.contactsheet

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import org.junit.After
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.prs.list.PullRequestMenuNode
import si.goat.mobile.features.prs.list.PullRequestNestedMenu
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.ModelPickerAccountBar
import si.goat.mobile.features.threads.detail.ModelPickerProviderTab
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.list.DeleteThreadConfirmDialog
import si.goat.mobile.features.threads.list.ThreadRowContextMenu
import si.goat.mobile.features.threads.list.ThreadRowMenuEntry
import si.goat.mobile.features.threads.list.formatThreadDeletionMessage
import si.goat.mobile.features.threads.newtask.NewTaskAlert
import si.goat.mobile.features.threads.newtask.NewTaskAlertDialog
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskPendingDraftSection
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.HomeFloatingBottomDock
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.preview.PreviewGoatCoreClient

/** On a Korean phone, text that the logic files write in English is shown in Korean, and names stay as they are. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta29KoreanCopyRobolectricTest {
    private val ui = ComposeWindowDriver()
    private lateinit var controller: ActivityController<ComponentActivity>

    @After
    fun close() {
        controller.pause().stop().destroy()
    }

    private fun show(content: @Composable () -> Unit) {
        controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        controller.get().setContent { GoatNativeTheme(darkTheme = false) { content() } }
        controller.start().resume().visible()
        ui.settle()
    }

    @Test
    fun anEmptyPullRequestListSpeaksKorean() {
        show { PullRequestEmptyState(title = "Couldn't load labels", detail = "Try another name.") }
        ui.assertShows("라벨을 불러오지 못했어요")
        ui.assertAbsent("Try another name.")
    }

    @Test
    fun aFilterMenuTranslatesItsRowsAndKeepsNames() {
        show {
            PullRequestNestedMenu(
                expanded = true,
                nodes = listOf(
                    PullRequestMenuNode("clear", "Clear saved views"),
                    PullRequestMenuNode("apply:1", "Open", isName = true),
                    PullRequestMenuNode("apply:2", "Bugs and chores", isName = true),
                ),
                onDismiss = {},
                onSelect = {},
            )
        }
        ui.assertAbsent("Clear saved views")
        ui.assertShows("Open")
        ui.assertShows("Bugs and chores")
    }

    @Test
    fun aThreadMenuTranslatesItsRowsAndKeepsGroupNames() {
        show {
            ThreadRowContextMenu(
                expanded = true,
                entries = listOf(
                    ThreadRowMenuEntry(id = "archive", title = "Archive", action = null),
                    ThreadRowMenuEntry(id = "group", title = "In 2 hours", action = null, titleIsName = true),
                    ThreadRowMenuEntry(id = "snooze", title = "In 3 hours", action = null),
                ),
                onDismiss = {},
                onAction = {},
            )
        }
        ui.assertShows("보관")
        ui.assertShows("In 2 hours")
        ui.assertShows("3시간 후")
    }

    @Test
    fun deletingAThreadNamesItInKorean() {
        show {
            DeleteThreadConfirmDialog(
                message = formatThreadDeletionMessage("Fix login", isRemoteMachine = false, remoteMachineName = null, softDeleteReceipts = true),
                onDismiss = {},
                onConfirm = {},
            )
        }
        ui.assertShows("“Fix login”이(가) 최근 삭제됨으로 이동해요.")
        ui.assertAbsent("Delete thread?")
    }

    @Test
    fun aSavedDraftSaysItsStateOnceInKorean() {
        val project = NewTaskProjectRef("mini", "website")
        val pending = listOf(
            NewTaskDraftState(requestId = "a", project = project, text = "Fix login"),
            NewTaskDraftState(requestId = "b", text = "Write notes"),
        )
        show {
            CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) { NewTaskPendingDraftSection(PreviewGoatCoreClient(), pending) }
        }
        ui.assertShows("초안 · website")
        ui.assertAbsent("Draft")
    }

    @Test
    fun aProjectNameInADialogStaysAsItIs() {
        show { NewTaskAlertDialog(NewTaskAlert("Project already exists", "Archive", messageIsName = true), onDismiss = {}) }
        ui.assertShows("Archive")
        ui.assertAbsent("Project already exists")
    }

    @Test
    fun theHomeDockSpeaksKorean() {
        show { HomeFloatingBottomDock(selectedTab = WorkspaceTab.BOTS, needsYouCount = 2, onSelectTab = {}, onCreateNewThread = {}, onMessageGoat = {}) }
        ui.assertShows("GOAT에게 메시지 보내기")
    }

    @Test
    fun theThreadComposerAsksInKorean() {
        var state by mutableStateOf(ThreadUiState(threadId = "env-1::thr-1", hasSnapshot = true))
        show {
            ThreadComposerBar(state = state, onDraftChange = {}, onSend = {}, onStop = {}, onOpenModelPicker = {}, onRemoveAttachment = {})
        }
        ui.assertShows("무엇이든 물어보세요")
        state = state.copy(hasPendingApproval = true)
        ui.settle()
        ui.assertShows("피드백과 함께 거절")
        state = state.copy(hasPendingApproval = false, hasSnapshot = false)
        ui.settle()
        ui.assertShows("메시지를 보내려면 호스트를 연결하세요")
    }

    @Test
    fun theAccountSwitcherSpeaksKoreanAndKeepsTheName() {
        val models = listOf("codex" to "Codex", "work" to "work").map { (id, name) ->
            ComposerModelOption(
                id = "gpt-6-sol", label = "Sol", provider = name, efforts = emptyList(), modes = emptyList(),
                providerInstanceId = id, providerDriver = "codex", providerHasSiblings = true,
            )
        }
        show { Column { ModelPickerAccountBar(models, ModelPickerProviderTab.Provider("work", "work"), onSelectTab = {}) } }
        ui.assertShows("Codex 계정 사용")
        ui.assertAbsent("Use account")
    }
}
