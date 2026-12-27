package si.goat.mobile

import android.app.Application
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import androidx.compose.runtime.CompositionLocalProvider
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.list.ProjectSectionsSource
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadsProjectViewTest
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** The thread list of a computer that counts its threads, in Light and Dark. Written as pictures while AND_B31_RENDER_DIR names a folder. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta38ThreadsRenderTest {
    private val titles = listOf("Fix the relay reconnect", "Release notes for v0.1.0", "Threads list paging", "Review the upload retry", "Clean up old worktrees", "Bot replies in Korean")

    private fun TestScope.host() = ZeroIdleHost(this).apply {
        fun JSONObject.under(owner: String) = put("launchedBy", JSONObject().put("threadId", owner).put("kind", "launch").put("via", "launch"))
        thread("run", project = "p1", minute = 990) { put("title", "Ship the Android nightly").put("status", "running").put("activeRunId", "r") }
        thread("ask", project = "p2", minute = 980) { put("title", "Choose the logo size").put("status", "needs_you").put("needsYou", JSONObject().put("kind", "question")) }
        thread("lead", project = "p1", minute = 970) { put("title", "Coordinate the release") }
        repeat(24) { thread("c$it", minute = it) { under("lead"); if (it < 2) put("unread", true) } }
        repeat(52) { n -> thread("t$n", project = listOf("p1", "p2", "p3", null)[n % 4], minute = 900 - n) { put("title", titles[n % titles.size] + if (n < 6) "" else " (" + n + ")") } }
    }

    private fun TestScope.show(look: String, language: String, sections: ProjectSectionsSource? = null, act: (Beta25TestScreen, ThreadsViewModel, ZeroIdleHost) -> Unit) {
        RuntimeEnvironment.setQualifiers("+$language-$look")
        val host = host()
        val projects = listOf("p1" to "goat", "p2" to "website", "p3" to "notes")
        host.computer.emit(
            JSONObject().put("type", "projects").put(
                "projects", JSONArray(projects.map { (id, name) -> JSONObject().put("id", id).put("title", name).put("workspaceRoot", "/work/" + name) }),
            ),
        )
        host.answer()
        val list = host.list(sections = sections)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val screen = Beta25TestScreen {
            GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { ThreadsScreen(host.computer.client, null, {}, list) } }
        }
        try { act(screen, list, host) } finally { screen.close() }
    }

    private fun each(act: TestScope.(look: String, language: String, name: String) -> Unit) {
        for (language in listOf("en", "ko")) for (look in listOf("notnight", "night")) runTest(UnconfinedTestDispatcher()) {
            act(look, language, language + "-" + if (look == "night") "dark" else "light")
        }
    }

    @Test
    fun theThreadsShelfClosedAndOpen() = each { look, language, name ->
        show(look, language) { screen, list, _ ->
            val header = (if (language == "ko") "스레드" else "Threads") + " 53"
            assertTrue("$name ${screen.texts()}", screen.has(header))
            screen.save("b38-shelf-closed-$name")
            list.toggleSettledShelf()
            screen.settle()
            assertTrue("$name ${list.uiState.value.paging}", list.uiState.value.paging.left == 43)
            screen.scrollBy(4_000f)
            val last = if (language == "ko") listOf("20개 더 보기", "43개 남음") else listOf("Show 20 more", "43 left")
            assertTrue("$name ${screen.texts()}", last.all(screen::has))
            screen.save("b38-shelf-open-$name")
        }
    }

    @Test
    fun theMenuWithTheOrder() = each { look, language, name ->
        show(look, language) { screen, list, _ ->
            screen.click(if (language == "ko") "보기 및 정렬" else "View and sort")
            assertTrue("$name ${screen.texts()}", (if (language == "ko") listOf("정렬", "최근 활동", "생성일") else listOf("Sort By", "Last activity", "Created")).all(screen::has))
            screen.save("b38-menu-$name")
            screen.click(if (language == "ko") "생성일" else "Created")
            assertTrue(list.uiState.value.threadOrder == si.goat.mobile.core.ffi.RustThreadOrder.CREATED)
        }
    }

    @Test
    fun theProjectViewAndItsMenu() = each { look, language, name ->
        show(look, language, ThreadsProjectViewTest.SCRIPTED) { screen, list, _ ->
            val korean = language == "ko"
            screen.click(if (korean) "보기 및 정렬" else "View and sort")
            assertTrue("$name ${screen.texts()}", (if (korean) listOf("그룹화", "GOAT 기본", "프로젝트") else listOf("Group By", "GOAT default", "Project")).all(screen::has))
            screen.save("b38-menu-projects-$name")
            screen.click(if (korean) "프로젝트" else "Project")
            screen.settle()
            assertTrue(list.uiState.value.byProject)
            screen.save("b38-projects-$name")
            list.toggleProject(list.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ProjectHeader>().first())
            screen.settle()
            screen.save("b38-projects-closed-$name")
        }
    }
}
