package si.goat.mobile.ui.adaptive.palette

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.palette.SearchRange
import si.goat.mobile.features.adaptive.palette.SearchTextPart
import si.goat.mobile.features.adaptive.palette.ThreadOpenStats
import si.goat.mobile.features.adaptive.palette.ThreadSearchOptions
import si.goat.mobile.features.adaptive.palette.ThreadSearchPullRequest
import si.goat.mobile.features.adaptive.palette.ThreadSearchSubject
import si.goat.mobile.features.adaptive.palette.foldSearchQuery
import si.goat.mobile.features.adaptive.palette.pickedQuery
import si.goat.mobile.features.adaptive.palette.rankSearchItems
import si.goat.mobile.features.adaptive.palette.recordThreadOpen
import si.goat.mobile.features.adaptive.palette.scoreThreadSearch
import si.goat.mobile.features.adaptive.palette.splitSearchText
import si.goat.mobile.features.adaptive.palette.threadRecentUse

/** Joined words, emoji, CJK text and references, and how a search text is split and folded. */
class PaletteSearchRankingTest {

    private companion object {
        // Date.UTC(2026, 9, 23) = 2026-10-23T00:00:00Z
        const val NOW: Long = 1_792_713_600_000L
        const val DAY: Long = 24L * 60L * 60L * 1000L
    }

    private fun thread(
        title: String,
        id: String? = null,
        branch: String? = null,
        projectTitle: String? = null,
        environmentLabel: String? = null,
        pullRequests: List<ThreadSearchPullRequest> = emptyList(),
        activityAt: Long? = NOW - 30L * DAY,
        opens: ThreadOpenStats? = null,
    ): ThreadSearchSubject = ThreadSearchSubject(
        id = id,
        title = title,
        branch = branch,
        projectTitle = projectTitle,
        environmentLabel = environmentLabel,
        pullRequests = pullRequests,
        activityAt = activityAt,
        opens = opens,
    )

    private fun rankTitles(query: String, threads: List<ThreadSearchSubject>): List<String> {
        val normalized = foldSearchQuery(query)
        return rankSearchItems(threads) { subject, options ->
            scoreThreadSearch(normalized, subject, NOW, ThreadSearchOptions(typos = options.typos))
        }.map { it.item.title }
    }

    @Test
    fun readsJoinedWordsNumbersEmojiCjkAndReferences() {
        val numbered = listOf(
            thread("Upgrade to pnpm 12"),
            thread("GPT-5 eval"),
            thread("iOS 26 support"),
            thread("Other"),
        )
        assertEquals(listOf("Upgrade to pnpm 12"), rankTitles("pnpm12", numbered))
        assertEquals(listOf("GPT-5 eval"), rankTitles("gpt5", numbered))
        assertEquals(listOf("iOS 26 support"), rankTitles("ios26", numbered))
        assertEquals(emptyList<String>(), rankTitles("pnpm13", numbered))

        val joined = listOf(
            thread("VS Code extension settings"),
            thread("Fix UI bug in sidebar"),
            thread("I plan to open source all of lakebed in the next few weeks"),
        )
        assertEquals(listOf("VS Code extension settings"), rankTitles("vscode", joined))
        assertEquals(listOf("Fix UI bug in sidebar"), rankTitles("fixuibug", joined))
        assertEquals(emptyList<String>(), rankTitles("lint", joined))
        assertEquals(emptyList<String>(), rankTitles("inth", listOf(thread("Show skill names in thread overview"))))
        assertEquals(emptyList<String>(), rankTitles("tos", listOf(thread("Move Client State to Server"))))
        assertEquals(listOf("GOAT 2 Pen vs Gemini"), rankTitles("goat2p", listOf(thread("GOAT 2 Pen vs Gemini"))))
        assertEquals(listOf("Fix sidebar lag"), rankTitles("\"sidebar lag\"", listOf(thread("Fix sidebar lag"))))
        assertEquals(listOf("Caf\u00E9 menu"), rankTitles("cafe\u0301", listOf(thread("Caf\u00E9 menu"))))
        assertEquals(listOf("Migrate to Go modules"), rankTitles("gomod", listOf(thread("Migrate to Go modules"))))
        assertEquals(0.6, scoreThreadSearch("vscode", thread("Fixvscode and VS Code"), NOW)!!.quality, 1e-9)
        assertTrue(
            rankTitles(
                "vscode",
                listOf(
                    thread("VS Code remote support"),
                    thread("Old work", branch = "vscode", activityAt = NOW - 400L * DAY),
                ),
            ).contains("VS Code remote support"),
        )

        assertEquals("a".repeat(31), pickedQuery("${"a".repeat(31)}\uD83D\uDE80"))
        assertEquals("upl", pickedQuery("  Upl "))
        val spaced = "investigate    workspace thread reset bug"
        assertEquals(pickedQuery(foldSearchQuery(spaced)), pickedQuery(spaced))

        assertEquals(
            listOf("\uD83D\uDE80 Launch checklist"),
            rankTitles("\uD83D\uDE80", listOf(thread("\uD83D\uDE80 Launch checklist"), thread("Launch notes"))),
        )
        assertNotNull(scoreThreadSearch("\u641C\u7D22", thread("\u5B9E\u73B0\u5168\u6587\u641C\u7D22"), NOW))
        assertNotNull(scoreThreadSearch("\u691C\u7D22", thread("\u65B0\u3057\u3044\u691C\u7D22\u6A5F\u80FD"), NOW))

        var dailyOpens = recordThreadOpen(null, NOW - 60L * DAY, null)
        for (day in 59 downTo 1) dailyOpens = recordThreadOpen(dailyOpens, NOW - day * DAY, null)
        assertEquals(
            listOf("Share auth across worktrees", "Fix oauth redirect"),
            rankTitles(
                "auth",
                listOf(
                    thread("Fix oauth redirect", activityAt = NOW, opens = dailyOpens),
                    thread("Share auth across worktrees", activityAt = NOW - 90L * DAY),
                ),
            ),
        )

        val fixThreads = listOf(thread("Fix sidebar lag"), thread("Unrelated work"))
        assertEquals(listOf("Fix sidebar lag"), rankTitles("fixsid", fixThreads))
        assertEquals(listOf("Feature: Fix sidebar lag"), rankTitles("fixsid", listOf(thread("Feature: Fix sidebar lag"))))
        assertEquals(
            listOf(SearchRange(0, 3), SearchRange(4, 7)),
            scoreThreadSearch("fixsid", fixThreads[0], NOW)?.ranges,
        )
        assertEquals(emptyList<String>(), rankTitles("fsl", fixThreads))

        val unrelated = listOf(
            thread("Projectless threads without Git"),
            thread("Concern about connection setup"),
            thread("Simplify worktree thread creation"),
            thread("Start a new conversation"),
            thread("Setting up the sentinel"),
            thread("I plan to open source all of lakebed in the next few weeks"),
            thread("Design notes"),
            thread("Link pull request to thread"),
        )
        for (query in listOf("posthog", "cron", "stripe", "gpu", "fxsb", "lint", "deno")) {
            assertEquals(query, emptyList<String>(), rankTitles(query, unrelated))
        }

        val refSubject = thread(
            "Trim model lists",
            id = "thread-5fe6f59c-4976",
            environmentLabel = "BeeBox",
            pullRequests = listOf(
                ThreadSearchPullRequest(
                    number = 22889,
                    references = listOf("goat-si/goat#22889", "https://github.com/goat-si/goat/pull/22889"),
                ),
            ),
        )
        for (query in listOf(
            "goat#22889",
            "github.com/goat-si/goat/pull/22889",
            "https://github.com/goat-si/goat/pull/22889/files",
            "5fe6f59c",
            "beebox",
        )) {
            assertNotNull(query, scoreThreadSearch(foldSearchQuery(query), refSubject, NOW))
        }
        assertNull(scoreThreadSearch("github.com", refSubject, NOW))
        for (query in listOf("github.com/goat-si/goat/pull/2288", "goat#2288")) {
            assertNull(query, scoreThreadSearch(foldSearchQuery(query), refSubject, NOW))
        }
    }

    @Test
    fun splitSearchTextThreadRecentUseAndFoldSearchQuery() {
        assertEquals(
            listOf(
                SearchTextPart("Fix ", false, 0),
                SearchTextPart("sidebar", true, 4),
                SearchTextPart(" lag", false, 11),
            ),
            splitSearchText("Fix sidebar lag", listOf(SearchRange(4, 11))),
        )
        assertEquals(
            listOf(SearchTextPart("Exact", true, 0)),
            splitSearchText("Exact", listOf(SearchRange(0, 5))),
        )
        assertEquals(
            listOf(SearchTextPart("", false, 0)),
            splitSearchText("", emptyList()),
        )

        assertEquals(NOW, threadRecentUse(thread("A", activityAt = NOW, opens = null)))
        assertEquals(
            NOW + 5_000L,
            threadRecentUse(thread("A", activityAt = NOW, opens = ThreadOpenStats(NOW + 5_000L, 1.0))),
        )
        assertEquals(0L, threadRecentUse(thread("A", activityAt = null, opens = null)))

        assertEquals("cafe don't \u03BF\u03C3", foldSearchQuery("  \"Caf\u00E9   don\u2019t  \u039F\u03A3\"  "))
        assertEquals("cafe", foldSearchQuery("cafe\u0301"))
        assertEquals("", foldSearchQuery("\u00B4\u00B4\u00B4"))
    }
}
