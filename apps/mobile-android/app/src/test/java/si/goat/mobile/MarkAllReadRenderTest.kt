package si.goat.mobile

import android.app.Application
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Priority before and after Mark all as read, in Light and Dark, while the computer has not answered. Written as pictures while
 * AND_B31_RENDER_DIR names a folder.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class MarkAllReadRenderTest {
    @Test
    fun everyUnreadRowOfPriorityIsReadAtTheTap() {
        for (look in listOf("notnight", "night")) runTest(UnconfinedTestDispatcher()) {
            RuntimeEnvironment.setQualifiers("+en-$look")
            val host = ZeroIdleHost(this)
            host.thread("ask", project = "p2", minute = 990) { put("title", "Choose the logo size").put("status", "needs_you").put("needsYou", JSONObject().put("kind", "question")) }
            host.thread("run", minute = 980) { put("title", "Ship the Android nightly").put("status", "running").put("activeRunId", "r") }
            val unread = listOf("Fix the relay reconnect", "Release notes for v0.1.0", "Threads list paging", "Review the upload retry", "Clean up old worktrees")
            unread.forEachIndexed { n, title -> host.thread("u$n", minute = 970 - n) { put("title", title).put("unread", true) } }
            repeat(4) { n -> host.thread("t$n", project = "p3", minute = 900 - n) { put("title", "Bot replies in Korean (${n + 1})") } }
            val projects = listOf("p1" to "goat", "p2" to "website", "p3" to "notes")
            host.computer.emit(
                JSONObject().put("type", "projects").put(
                    "projects", JSONArray(projects.map { (id, name) -> JSONObject().put("id", id).put("title", name).put("workspaceRoot", "/work/$name") }),
                ),
            )
            host.answer()
            host.computer.hostStatus { put("markReadMany", true) }
            host.computer.hold("mark_read_many")
            val list = host.list()
            val screen = Beta25TestScreen {
                GoatNativeTheme {
                    CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())) {
                        ThreadsScreen(host.computer.client, null, {}, list)
                    }
                }
            }
            try {
                val name = if (look == "night") "dark" else "light"
                assertTrue("${screen.texts()}", screen.has("Priority (7)"))
                screen.save("mark-all-read-1-unread-$name")
                screen.click("Priority actions")
                screen.click("Mark all as read")
                screen.settle()
                assertEquals(5, host.computer.sent("mark_read_many").single().getJSONArray("entries").length())
                assertEquals(emptyList<String>(), host.computer.client.workspace.value.threads.filter { it.unreadCount > 0 }.map { it.title })
                assertTrue("${screen.texts()}", screen.has("Priority (2)") && screen.has("Threads 9"))
                screen.save("mark-all-read-2-read-$name")
            } finally {
                screen.close()
            }
        }
    }
}
