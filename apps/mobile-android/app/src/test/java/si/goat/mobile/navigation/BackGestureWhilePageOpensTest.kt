package si.goat.mobile.navigation

import android.app.Application
import androidx.activity.BackEventCompat
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.Beta33NoMagnifier
import si.goat.mobile.Beta33TouchScreen
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceLayout
import si.goat.mobile.features.adaptive.rememberAdaptiveWorkspaceController

/**
 * A person opens a page and swipes back at once. The page they came from is still sliding out then, and the back gesture shows
 * that same page under the finger. It may only be on screen once: Compose ends the app when saved state has one key twice.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi", shadows = [Beta33NoMagnifier::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class BackGestureWhilePageOpensTest {
    private val first = GoatRoute.ThreadReview(GoatThreadRef("env-1", "first"))
    private val second = GoatRoute.ThreadReview(GoatThreadRef("env-1", "second"))

    private fun navigator() = GoatNavigator(
        GoatNavigationState(),
        GoatDestinationRegistry().apply {
            register(GoatRouteName.ThreadReview) { route -> BasicText("page " + (route as GoatRoute.ThreadReview).ref.threadId) }
        },
    )

    private fun swipeBackWhileTheSecondPageOpens(host: @Composable (GoatNavigator) -> Unit) {
        val navigator = navigator()
        var crash: Throwable? = null
        val handler = Thread.getDefaultUncaughtExceptionHandler()
        val threadHandler = Thread.currentThread().uncaughtExceptionHandler
        Thread.currentThread().setUncaughtExceptionHandler { _, error -> crash = crash ?: error }
        val screen = Beta33TouchScreen { host(navigator) }
        try {
            navigator.push(first)
            screen.settle(120)
            assertTrue("the first page is open: ${screen.texts()}", screen.has("page first"))

            navigator.push(second)
            screen.settle(3)
            assertTrue("the second page is still opening: ${screen.texts()}", screen.has("page first") && screen.has("page second"))

            val back = screen.activity.onBackPressedDispatcher
            back.dispatchOnBackStarted(BackEventCompat(0f, 400f, 0f, BackEventCompat.EDGE_LEFT))
            back.dispatchOnBackProgressed(BackEventCompat(40f, 400f, 0.2f, BackEventCompat.EDGE_LEFT))
            screen.settle(3)
            assertNull("the gesture ended the app: $crash", crash)
            assertEquals("the page below shows once", 1, screen.count("page first"))

            back.dispatchOnBackProgressed(BackEventCompat(200f, 400f, 0.7f, BackEventCompat.EDGE_LEFT))
            screen.settle(120)
            assertNull("the gesture ended the app: $crash", crash)
            assertEquals("the page below stays under the finger", 1, screen.count("page first"))

            back.onBackPressed()
            screen.settle(120)
            assertNull("the pop ended the app: $crash", crash)
            assertEquals(listOf("page first"), screen.texts().filter { it.startsWith("page") })
            assertEquals(1, navigator.stack.size)
        } finally {
            screen.close()
            Thread.currentThread().uncaughtExceptionHandler = threadHandler
            Thread.setDefaultUncaughtExceptionHandler(handler)
        }
    }

    @Test
    fun onAPhone() = swipeBackWhileTheSecondPageOpens { navigator -> GoatNavigationHost(navigator) {} }

    @Test
    @Config(qualifiers = "w1280dp-h900dp-land-xhdpi")
    fun besideTheList() = swipeBackWhileTheSecondPageOpens { navigator ->
        AdaptiveWorkspaceLayout(
            navigator = navigator,
            controller = rememberAdaptiveWorkspaceController(),
            inboxBadgeCount = 0,
            hubConnected = true,
            onStartNewTask = null,
            sidebar = { Box(Modifier.size(40.dp)) },
            homeContent = { Box(Modifier.size(40.dp)) },
            compactContent = { Box(Modifier.size(40.dp)) },
        )
    }
}
