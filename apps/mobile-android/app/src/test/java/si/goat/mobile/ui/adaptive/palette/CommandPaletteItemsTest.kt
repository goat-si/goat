package si.goat.mobile.ui.adaptive.palette

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.adaptive.palette.CommandPaletteItem
import si.goat.mobile.features.adaptive.palette.CommandPaletteItemKind
import si.goat.mobile.features.adaptive.palette.CommandPaletteResult
import si.goat.mobile.features.adaptive.palette.PALETTE_SECONDARY_LIMIT
import si.goat.mobile.features.adaptive.palette.PALETTE_THREAD_LIMIT
import si.goat.mobile.features.adaptive.palette.SearchMatchHint
import si.goat.mobile.features.adaptive.palette.SearchRange
import si.goat.mobile.features.adaptive.palette.ThreadSearchSubject
import si.goat.mobile.features.adaptive.palette.filterCommandPaletteItems
import si.goat.mobile.features.adaptive.palette.memoryPaletteItem
import si.goat.mobile.features.adaptive.palette.nextPaletteIndex

/**
 * Unit tests for [filterCommandPaletteItems], [nextPaletteIndex], and [memoryPaletteItem].
 *
 * Ported from `apps/mobile/src/features/keyboard/commandPaletteItems.test.ts`.
 */
class CommandPaletteItemsTest {

    private companion object {
        // Date.UTC(2026, 9, 23) = 2026-10-23T00:00:00Z
        const val NOW: Long = 1_792_713_600_000L
    }

    private fun makeItem(
        key: String,
        title: String,
        kind: CommandPaletteItemKind,
        searchTerms: List<String> = emptyList(),
        secondary: Boolean = false,
        threadSearch: ThreadSearchSubject? = if (kind == CommandPaletteItemKind.THREAD) {
            ThreadSearchSubject(title = title, activityAt = NOW)
        } else {
            null
        },
        run: () -> Unit = { error("Unexpected run for $key") },
    ): CommandPaletteItem = CommandPaletteItem(
        key = key,
        kind = kind,
        title = title,
        searchTerms = searchTerms,
        threadSearch = threadSearch,
        secondary = secondary,
        run = run,
    )

    private val baseItems = listOf(
        makeItem("new", "New thread in\u2026", CommandPaletteItemKind.ACTION, listOf("project", "create")),
        makeItem("settings", "Open settings", CommandPaletteItemKind.ACTION, listOf("preferences")),
        makeItem("project", "Mobile app", CommandPaletteItemKind.PROJECT, listOf("/workspaces/mobile", "new thread")),
        makeItem("siva:one", "Keyboard shortcuts", CommandPaletteItemKind.THREAD),
        makeItem("mac:one", "Mobile app layout", CommandPaletteItemKind.THREAD),
    )

    private fun keys(results: List<CommandPaletteResult>): List<String> =
        results.map { it.item.key }

    @Test
    fun ranksLikeWebPaletteWholeWordsFirstWithEveryTokenRequired() {
        // A thread active today outranks a project that matches as well, but not one whose whole
        // name was typed.
        assertEquals(
            listOf("mac:one", "project"),
            keys(filterCommandPaletteItems(baseItems, "mobile", emptyList(), NOW)),
        )
        assertEquals(
            listOf("project", "mac:one"),
            keys(filterCommandPaletteItems(baseItems, " MOBILE app ", emptyList(), NOW)),
        )
        assertEquals(
            listOf("siva:one"),
            keys(filterCommandPaletteItems(baseItems, "keyboard short", emptyList(), NOW)),
        )
    }

    @Test
    fun listsMessageMatchesAfterOtherResultsOnceExceptInActionsOnlyMode() {
        val results = filterCommandPaletteItems(
            baseItems,
            "layout",
            listOf("siva:one", "mac:one"),
            NOW,
        )
        assertEquals(
            listOf("mac:one" to false, "siva:one" to true),
            results.map { it.item.key to it.fromMessages },
        )
        assertEquals(
            emptyList<CommandPaletteResult>(),
            filterCommandPaletteItems(baseItems, "> layout", listOf("siva:one"), NOW),
        )
    }

    @Test
    fun emptyQueryOmitsProjectsAndLeadingGreaterThanRestrictsToActions() {
        assertEquals(
            listOf("new", "settings", "siva:one", "mac:one"),
            keys(filterCommandPaletteItems(baseItems, "   ", listOf("siva:one"), NOW)),
        )
        assertEquals(
            listOf("new", "settings"),
            keys(filterCommandPaletteItems(baseItems, ">", listOf("siva:one"), NOW)),
        )
        assertEquals(
            listOf("settings"),
            keys(filterCommandPaletteItems(baseItems, "> settings", emptyList(), NOW)),
        )
    }

    @Test
    fun secondaryItemRanksLastWithoutLiftingItsGroupAndRespectsGroupLimits() {
        val openThread = makeItem(
            key = "t-open",
            title = "Deploy checklist",
            kind = CommandPaletteItemKind.THREAD,
            secondary = true,
            threadSearch = ThreadSearchSubject(title = "Deploy checklist", activityAt = NOW),
        )
        val otherThread = makeItem(
            key = "t-other",
            title = "Deploy notes",
            kind = CommandPaletteItemKind.THREAD,
            threadSearch = ThreadSearchSubject(title = "Deploy notes", activityAt = NOW - 86_400_000L),
        )
        val action = makeItem("a-deploy", "Deploy workspace", CommandPaletteItemKind.ACTION)
        val ranked = filterCommandPaletteItems(listOf(openThread, otherThread, action), "deploy", emptyList(), NOW)
        assertEquals(listOf("a-deploy", "t-other", "t-open"), keys(ranked))

        // Only a secondary thread matches -> its groupQuality is 0 so project group ranks first.
        val project = makeItem("p-only", "Deployer", CommandPaletteItemKind.PROJECT)
        val secondaryOnly = filterCommandPaletteItems(listOf(openThread, project), "deploy", emptyList(), NOW)
        assertEquals(listOf("p-only", "t-open"), keys(secondaryOnly))

        // Verify PALETTE_THREAD_LIMIT (20) and PALETTE_SECONDARY_LIMIT (3) when threads match.
        val manyThreads = List(25) { i ->
            makeItem("t-$i", "Alpha thread $i", CommandPaletteItemKind.THREAD)
        }
        val manyActions = List(6) { i ->
            makeItem("a-$i", "Alpha action $i", CommandPaletteItemKind.ACTION)
        }
        val limited = filterCommandPaletteItems(manyActions + manyThreads, "alpha", emptyList(), NOW)
        assertEquals(
            PALETTE_SECONDARY_LIMIT,
            limited.count { it.item.kind == CommandPaletteItemKind.ACTION },
        )
        assertEquals(
            PALETTE_THREAD_LIMIT,
            limited.count { it.item.kind == CommandPaletteItemKind.THREAD },
        )

        // Actions-only mode (`>`) is NOT capped to PALETTE_SECONDARY_LIMIT.
        val allActions = filterCommandPaletteItems(manyActions + manyThreads, ">alpha", emptyList(), NOW)
        assertEquals(6, allActions.size)
    }

    @Test
    fun populatesTitleRangesAndMatchHintWhenTitleDoesNotMatch() {
        val branchThread = makeItem(
            key = "t-branch",
            title = "Trim model lists",
            kind = CommandPaletteItemKind.THREAD,
            threadSearch = ThreadSearchSubject(
                title = "Trim model lists",
                branch = "goat/cleanup-payloads",
                activityAt = NOW,
            ),
        )
        val byTitle = filterCommandPaletteItems(listOf(branchThread), "model", emptyList(), NOW)
        assertEquals(listOf(SearchRange(5, 10)), byTitle.single().titleRanges)
        assertNull(byTitle.single().matchHint)

        val byBranch = filterCommandPaletteItems(listOf(branchThread), "cleanup", emptyList(), NOW)
        assertEquals(emptyList<SearchRange>(), byBranch.single().titleRanges)
        assertEquals(
            SearchMatchHint("Branch", "cleanup-payloads", listOf(SearchRange(0, 7))),
            byBranch.single().matchHint,
        )
    }

    @Test
    fun nextPaletteIndexWrapsForwardBackwardAndHandlesEmpty() {
        assertEquals(0, nextPaletteIndex(0, 1, 0))
        assertEquals(0, nextPaletteIndex(0, -1, 0))
        assertEquals(1, nextPaletteIndex(0, 1, 5))
        assertEquals(0, nextPaletteIndex(4, 1, 5))
        assertEquals(4, nextPaletteIndex(0, -1, 5))
        assertEquals(1, nextPaletteIndex(2, -1, 5))
        assertEquals(0, nextPaletteIndex(0, 1, 1))
        assertEquals(0, nextPaletteIndex(0, -1, 1))
    }

    @Test
    fun memoryPaletteItemFindsAliasesAndRunsOnlyWhenSelected() {
        var opens = 0
        val item = memoryPaletteItem("\uBA54\uBAA8\uB9AC \uC5F4\uAE30") { opens++ }
        assertEquals("\uBA54\uBAA8\uB9AC \uC5F4\uAE30", item.title)
        for (alias in listOf("open memory", "forget", "conflict", "revert", "sync", "import")) {
            assertEquals(
                alias,
                listOf(CommandPaletteResult(item = item, titleRanges = emptyList())),
                filterCommandPaletteItems(listOf(item), ">$alias", emptyList(), NOW),
            )
        }
        assertEquals(0, opens)
        item.run()
        assertEquals(1, opens)
    }
}
