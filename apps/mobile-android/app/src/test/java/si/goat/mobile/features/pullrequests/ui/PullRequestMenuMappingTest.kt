package si.goat.mobile.features.pullrequests.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.list.PullRequestMenuNode
import si.goat.mobile.features.prs.list.pullRequestMenuItems
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.GoatMenuGroup
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.features.prs.ui.toGoatMenuAction

/** The pull request menus draw through lane A4's GoatMenu: check marks, destructive rows, submenus and search. */
class PullRequestMenuMappingTest {
    @Test
    fun aMenuItemBecomesASharedMenuAction() {
        var chosen: String? = null
        val action = PullRequestMenuItem("close", "Close pull request", subtitle = "Asks first", enabled = false, destructive = true, checked = true)
            .toGoatMenuAction { chosen = it.id }
        assertEquals("Close pull request", action.title)
        assertEquals("Asks first", action.subtitle)
        assertFalse(action.enabled)
        assertTrue(action.destructive)
        assertTrue(action.selected)
        action.onClick()
        assertEquals("close", chosen)
    }

    @Test
    fun nestedNodesBecomeSubmenusWithASearchRow() {
        val chosen = mutableListOf<String>()
        val items = pullRequestMenuItems(
            listOf(
                PullRequestMenuNode(
                    id = "labels",
                    title = "Labels",
                    subactions = listOf(
                        PullRequestMenuNode(id = "labels:search", title = "Search labels", isSearch = true),
                        PullRequestMenuNode(id = "labels:android", title = "android", checked = true),
                    ),
                ),
                PullRequestMenuNode(id = "reset", title = "Reset filters", destructive = true),
            ),
        ) { chosen += it }
        val group = items[0] as GoatMenuGroup
        assertEquals("Labels", group.title)
        assertFalse(group.inline)
        val search = group.items[0] as GoatMenuAction
        assertNotNull(search.icon)
        val android = group.items[1] as GoatMenuAction
        assertTrue(android.selected)
        assertNull(android.icon)
        android.onClick()
        val reset = items[1] as GoatMenuAction
        assertTrue(reset.destructive)
        reset.onClick()
        assertEquals(listOf("labels:android", "reset"), chosen)
    }
}
