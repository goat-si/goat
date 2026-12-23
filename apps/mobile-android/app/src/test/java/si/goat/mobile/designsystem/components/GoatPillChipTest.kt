package si.goat.mobile.designsystem.components

import androidx.compose.foundation.layout.Column
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.artifacts.ArtifactKindChip
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.designsystem.components.fleet.MachinePill
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.prs.list.PullRequestFilterChip

/** Beta .26, 1.3-1.5: every filter chip is a 34 dp pill in a 48 dp touch box. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], application = android.app.Application::class)
class GoatPillChipTest {

    private fun chips(selected: Boolean, body: (Beta22TestScreen) -> Unit) {
        val screen = Beta22TestScreen {
            GoatNativeTheme {
                Column {
                    MachinePill("Studio", onlineCount = 1, totalCount = 2, needsYouCount = 0, active = selected, compact = true, onClick = {})
                    GoatCompactChip("Terminals", accessibilityLabel = "Terminals", selected = selected, onClick = {})
                    GoatInboxPill("Unread", active = selected, count = 3, onClick = {})
                    GoatCountFilterChip("Running", 2, selected, onClick = {}, showAttentionDot = true)
                    PullRequestFilterChip("Open", accessibilityLabel = "Open", selected = selected, onClick = {})
                    ArtifactKindChip("Markdown", selected, onClick = {})
                    GoatLibraryChip("Project", onClick = {})
                }
            }
        }
        try {
            screen.settle()
            body(screen)
        } finally {
            screen.close()
        }
    }

    @Test
    fun allChipsShareOneHeightAndSelectingDoesNotChangeTheirSize() {
        val sizes = listOf(false, true).map { selected ->
            var found = emptyList<Pair<Float, Float>>()
            chips(selected) { found = it.sizesOf(GOAT_PILL_TAG) }
            found
        }
        assertEquals(7, sizes[0].size)
        assertEquals(List(7) { 34f }, sizes[0].map { it.second })
        assertEquals(sizes[0], sizes[1])
    }

    @Test
    fun thePillIsSmallerThanWhatAFingerHits() = chips(selected = false) { screen ->
        val (width, height) = screen.touchSizeAround(GOAT_PILL_TAG)
        assertEquals("the machine chip", 48f, height)
        assertTrue(width >= 48f)
        assertEquals(34f, screen.sizesOf(GOAT_PILL_TAG).first().second)
    }

    @Test
    fun aScreenReaderHearsWhichOneIsOn() {
        chips(selected = true) { assertTrue(it.isSelected("Terminals")); assertTrue(it.isSelected("Running 2")) }
        chips(selected = false) { assertFalse(it.isSelected("Terminals")) }
    }

    @Test
    fun theBotsHeaderKeepsItsTallerPill() {
        val screen = Beta22TestScreen {
            GoatNativeTheme { MachinePill("Studio", onlineCount = 1, totalCount = 1, needsYouCount = 0, onClick = {}) }
        }
        try {
            screen.settle()
            assertFalse(screen.hasTag(GOAT_PILL_TAG))
        } finally {
            screen.close()
        }
    }
}
