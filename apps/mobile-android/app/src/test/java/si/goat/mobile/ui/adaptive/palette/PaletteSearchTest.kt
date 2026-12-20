package si.goat.mobile.ui.adaptive.palette

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.palette.SearchMatchHint
import si.goat.mobile.features.adaptive.palette.SearchRange
import si.goat.mobile.features.adaptive.palette.ThreadOpenStats
import si.goat.mobile.features.adaptive.palette.ThreadSearchOptions
import si.goat.mobile.features.adaptive.palette.ThreadSearchPick
import si.goat.mobile.features.adaptive.palette.ThreadSearchPullRequest
import si.goat.mobile.features.adaptive.palette.ThreadSearchSubject
import si.goat.mobile.features.adaptive.palette.foldSearchQuery
import si.goat.mobile.features.adaptive.palette.rankSearchItems
import si.goat.mobile.features.adaptive.palette.scoreSearchTerms
import si.goat.mobile.features.adaptive.palette.scoreThreadSearch

/**
 * Unit tests for `scoreThreadSearch` (word starts, recency, picks, branches, typos, and hints).
 *
 * Ported from `packages/shared/src/paletteSearch.test.ts:1-350`.
 */
class PaletteSearchTest {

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
    fun ranksWholeWordsOverPrefixesOverNewerMidWordMatches() {
        assertEquals(
            listOf("Share auth across worktrees", "Authentication cleanup", "Fix oauth redirect"),
            rankTitles(
                "auth",
                listOf(
                    thread("Fix oauth redirect", activityAt = NOW),
                    thread("Authentication cleanup"),
                    thread("Share auth across worktrees"),
                ),
            ),
        )
        assertEquals(
            listOf("Auth across worktrees to share", "Share authentication cleanup"),
            rankTitles(
                "share auth",
                listOf(
                    thread(
                        "Share authentication cleanup",
                        activityAt = NOW,
                        opens = ThreadOpenStats(openedAt = NOW, score = 12.0),
                    ),
                    thread("Auth across worktrees to share", activityAt = NOW - 90L * DAY),
                ),
            ),
        )
        assertEquals(
            listOf("Polish UIs", "Parse ui tokens"),
            rankTitles(
                "ui",
                listOf(
                    thread("Parse ui tokens", activityAt = NOW - 200L * DAY),
                    thread(
                        "Polish UIs",
                        activityAt = NOW,
                        opens = ThreadOpenStats(openedAt = NOW, score = 12.0),
                    ),
                ),
            ),
        )
        assertEquals(
            listOf("Fix crash in sidebar", "Fix sidebar input focus", "Fix sidebar"),
            rankTitles(
                "fix in sidebar",
                listOf(
                    thread("Fix sidebar", activityAt = NOW - 200L * DAY),
                    thread(
                        "Fix crash in sidebar",
                        activityAt = NOW,
                        opens = ThreadOpenStats(openedAt = NOW, score = 12.0),
                    ),
                    thread(
                        "Fix sidebar input focus",
                        activityAt = NOW,
                        opens = ThreadOpenStats(openedAt = NOW, score = 6.0),
                    ),
                ),
            ),
        )
        assertEquals(
            listOf("Android build", "Fix auth and sync"),
            rankTitles(
                "and",
                listOf(
                    thread("Fix auth and sync", activityAt = NOW - 200L * DAY),
                    thread(
                        "Android build",
                        activityAt = NOW,
                        opens = ThreadOpenStats(openedAt = NOW, score = 12.0),
                    ),
                ),
            ),
        )
    }

    @Test
    fun treatsCamelCaseKebabPathAndDigitBoundariesAsWordStarts() {
        fun starts(title: String, query: String): List<SearchRange>? =
            scoreThreadSearch(query, thread(title), NOW)?.ranges

        assertEquals(listOf(SearchRange(9, 15)), starts("useThreadSearch hook", "search"))
        assertEquals(listOf(SearchRange(12, 16)), starts("fix/sidebar-perf", "perf"))
        assertEquals(listOf(SearchRange(15, 17)), starts("Upgrade to pnpm12", "12"))
        assertEquals(listOf(SearchRange(8, 11)), starts("Fix JSONSchema parsing", "sch"))
        assertEquals(listOf(SearchRange(8, 11)), starts("Fix HTTPServer crash", "ser"))
        assertEquals(listOf(SearchRange(12, 15)), starts("Rename index.ts", ".ts"))
        val githubaQuality = scoreThreadSearch("githuba", thread("GitHubActions setup"), NOW)?.quality
        assertNotNull(githubaQuality)
        assertTrue(githubaQuality!! < 1.0)
        assertEquals(
            listOf("Rename index.ts", "Fix parser.tsx"),
            rankTitles(".ts", listOf(thread("Fix parser.tsx"), thread("Rename index.ts"))),
        )
        assertNull(scoreThreadSearch("ci", thread("Decision log"), NOW))
    }

    @Test
    fun letsRecentActivityAndFrequentOpensDecideBetweenEqualMatches() {
        assertEquals(
            listOf("Goldbug processes", "Goldbug epilogue"),
            rankTitles(
                "goldbug",
                listOf(
                    thread("Goldbug epilogue", activityAt = NOW - 20L * DAY),
                    thread("Goldbug processes", activityAt = NOW - DAY),
                ),
            ),
        )
        assertEquals(
            listOf("Goldbug notes", "Goldbug processes"),
            rankTitles(
                "goldbug",
                listOf(
                    thread("Goldbug processes", activityAt = NOW - DAY),
                    thread(
                        "Goldbug notes",
                        activityAt = NOW - 40L * DAY,
                        opens = ThreadOpenStats(openedAt = NOW - DAY, score = 12.0),
                    ),
                ),
            ),
        )
    }

    @Test
    fun putsThreadPickedForQueryFirstWhenTypedAgain() {
        val threads = listOf(
            thread(
                "Release checklist",
                opens = ThreadOpenStats(
                    openedAt = NOW - 5L * DAY,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("rel", NOW - 5L * DAY)),
                ),
            ),
            thread("Relay pairing", activityAt = NOW),
        )
        assertEquals(listOf("Release checklist", "Relay pairing"), rankTitles("rel", threads))
        assertEquals(
            listOf("Share auth across worktrees", "Fix oauth redirect"),
            rankTitles(
                "auth",
                listOf(
                    thread(
                        "Fix oauth redirect",
                        opens = ThreadOpenStats(
                            openedAt = NOW - DAY,
                            score = 1.0,
                            picks = listOf(ThreadSearchPick("auth", NOW - DAY)),
                        ),
                    ),
                    thread("Share auth across worktrees"),
                ),
            ),
        )
        assertEquals(listOf("Relay pairing", "Release checklist"), rankTitles("re", threads))
        assertEquals(listOf("Relay pairing"), rankTitles("rela", threads))

        val stale = listOf(
            thread(
                "Release checklist",
                opens = ThreadOpenStats(
                    openedAt = NOW - 90L * DAY,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("rel", NOW - 90L * DAY)),
                ),
            ),
            thread("Relay pairing", activityAt = NOW),
        )
        assertEquals(listOf("Relay pairing", "Release checklist"), rankTitles("rel", stale))

        val reopened = listOf(
            thread(
                "Release checklist",
                opens = ThreadOpenStats(
                    openedAt = NOW - DAY,
                    score = 2.0,
                    picks = listOf(ThreadSearchPick("rel", NOW - 30L * DAY)),
                ),
            ),
            thread(
                "Relay pairing",
                opens = ThreadOpenStats(
                    openedAt = NOW - DAY,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("rel", NOW - DAY)),
                ),
            ),
        )
        assertEquals(listOf("Relay pairing", "Release checklist"), rankTitles("rel", reopened))

        val repicked = listOf(
            thread(
                "Deploy",
                opens = ThreadOpenStats(
                    openedAt = NOW - DAY,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("deploy", NOW - DAY)),
                ),
            ),
            thread(
                "Deploy timeout on Railway",
                opens = ThreadOpenStats(
                    openedAt = NOW,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("deploy", NOW)),
                ),
            ),
        )
        assertEquals(listOf("Deploy timeout on Railway", "Deploy"), rankTitles("deploy", repicked))

        val exact = listOf(
            thread(
                "Fix browser",
                opens = ThreadOpenStats(
                    openedAt = NOW,
                    score = 2.0,
                    picks = listOf(
                        ThreadSearchPick("fix browser", NOW),
                        ThreadSearchPick("fix", NOW - 2L * DAY),
                    ),
                ),
            ),
            thread(
                "Fix sidebar",
                opens = ThreadOpenStats(
                    openedAt = NOW - DAY,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("fix", NOW - DAY)),
                ),
            ),
        )
        assertEquals(listOf("Fix sidebar", "Fix browser"), rankTitles("fix", exact))

        val named = listOf(
            thread(
                "Lakebed perf audit",
                opens = ThreadOpenStats(
                    openedAt = NOW,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("lakebed perf", NOW)),
                ),
            ),
            thread("Lakebed"),
        )
        assertEquals(listOf("Lakebed", "Lakebed perf audit"), rankTitles("lakebed", named))
    }

    @Test
    fun findsBranchPastedWithWorktreePrefixAndRanksTitleAbovePrefix() {
        val branchSubject = thread("Cmd+K search", branch = "t3/cmdk-search-v2")
        assertNotNull(scoreThreadSearch(foldSearchQuery("t3/cmdk-search-v2"), branchSubject, NOW))
        assertNotNull(scoreThreadSearch(foldSearchQuery("t3/cmdk"), branchSubject, NOW))

        val busyOpens = ThreadOpenStats(openedAt = NOW, score = 6.0)
        assertEquals(
            "GOAT Connect Tunnel Lifecycle Review",
            rankTitles(
                "goat connect",
                listOf(
                    thread(
                        "Diagnose Connect provisioning failures",
                        branch = "goat/diagnose-connect",
                        projectTitle = "goat",
                        activityAt = NOW,
                        opens = busyOpens,
                    ),
                    thread("GOAT Connect Tunnel Lifecycle Review", projectTitle = "goat"),
                ),
            ).first(),
        )
        assertEquals(
            "T3 Code vs Gemini Token Volume",
            rankTitles(
                "t3code",
                listOf(
                    thread(
                        "Fix sidebar lag",
                        projectTitle = "t3code",
                        branch = "t3code/sidebar",
                        activityAt = NOW,
                        opens = busyOpens,
                    ),
                    thread("T3 Code vs Gemini Token Volume", projectTitle = "slophouse"),
                ),
            ).first(),
        )
    }

    @Test
    fun matchesPullRequestNumbersBranchesProjectsAndForgivesSingleTypo() {
        val subject = thread(
            "Trim model lists",
            branch = "t3/trim-mcp-models",
            projectTitle = "t3code",
            pullRequests = listOf(ThreadSearchPullRequest(22889, "Smaller MCP payloads")),
        )
        for (query in listOf("#22889", "22889", "trim mcp", "payloads t3code", "models trim")) {
            assertNotNull(query, scoreThreadSearch(foldSearchQuery(query), subject, NOW))
        }
        assertNull(scoreThreadSearch("trim lakebed", subject, NOW))

        val threads = listOf(thread("Hosting alternatives to Railway"), thread("Trim MCP model lists"))
        assertEquals(listOf("Hosting alternatives to Railway"), rankTitles("railwya", threads))
        assertEquals(listOf("Trim MCP model lists"), rankTitles("trim mpc", threads))
        assertEquals(
            listOf("Restore drag handles"),
            rankTitles("drga", listOf(thread("Restore drag handles"), thread("Organize indicators"))),
        )
        assertEquals(
            emptyList<String>(),
            rankTitles("22889", listOf(thread("Stats", pullRequests = listOf(ThreadSearchPullRequest(22189))))),
        )
        assertEquals(
            listOf("t3code perf audit"),
            rankTitles("t3coed", listOf(thread("t3code perf audit"), thread("Other"))),
        )
        assertEquals(listOf("Fix oauth2 redirect"), rankTitles("oath2", listOf(thread("Fix oauth2 redirect"))))
        assertEquals(
            listOf("De-risk idle tunnel cleanup", "Typesafe App Builder"),
            rankTitles(
                "ilde",
                listOf(thread("Typesafe App Builder"), thread("De-risk idle tunnel cleanup")),
            ),
        )
        assertEquals(emptyList<String>(), rankTitles("ing", listOf(thread("Nightly build fix"))))
        assertEquals(
            listOf("Server restart"),
            rankTitles("srv", listOf(thread("Server restart"), thread("Other"))),
        )
        assertEquals(listOf("Fix sidebar lag"), rankTitles("sidb", listOf(thread("Fix sidebar lag"))))
        assertEquals(emptyList<String>(), rankTitles("cron", listOf(thread("Config cleanup"))))
        assertEquals(listOf("Fix Sidebar Lag"), rankTitles("fix the sidebar", listOf(thread("Fix Sidebar Lag"))))
        assertEquals(emptyList<String>(), rankTitles("the", listOf(thread("Fix sidebar lag"))))
        assertEquals(listOf("Don\u2019t merge yet"), rankTitles("don't", listOf(thread("Don\u2019t merge yet"))))
        assertEquals(
            listOf("GitHub API usage"),
            rankTitles("githbu", listOf(thread("GitHub API usage"), thread("Other"))),
        )
        assertEquals(
            listOf("Fix macOS window"),
            rankTitles("macso", listOf(thread("Fix macOS window"), thread("Other"))),
        )
        assertEquals(
            listOf("Fix Cmd+Enter"),
            rankTitles("cmd enter", listOf(thread("Fix Cmd+Enter"), thread("Open links external"))),
        )
    }

    @Test
    fun handlesEmptyFoldedQueriesMatchHintsAndFlatBranchPrefixes() {
        assertEquals(listOf("Fix sidebar lag"), rankTitles("# fix", listOf(thread("Fix sidebar lag"))))
        assertEquals(emptyList<String>(), rankTitles("#", listOf(thread("Fix sidebar lag"))))
        assertEquals(emptyList<String>(), rankTitles("\u00B4\u00B4\u00B4", listOf(thread("Fix sidebar lag"))))
        assertNull(scoreSearchTerms("# fix", listOf("Fix sidebar")))

        val scattered = thread(
            "eMudhra certificate update request",
            pullRequests = listOf(
                ThreadSearchPullRequest(22645, "fix model picker"),
                ThreadSearchPullRequest(22649, "CI speedups"),
            ),
        )
        assertNull(scoreThreadSearch("fix ci", scattered, NOW))

        val lakebed = thread(
            "Weekly notes",
            projectTitle = "lakebed",
            pullRequests = listOf(ThreadSearchPullRequest(243, "perf: faster cold starts")),
        )
        assertEquals(
            SearchMatchHint("PR", "#243 perf: faster cold starts", listOf(SearchRange(5, 9))),
            scoreThreadSearch("lakebed perf", lakebed, NOW)?.explain?.invoke(),
        )

        val subject = thread(
            "Trim model lists",
            branch = "goat/cleanup-payloads",
            pullRequests = listOf(ThreadSearchPullRequest(22889, "Smaller MCP payloads")),
        )
        for (query in listOf("#22889", "pr 22889", "pr22889", "pull request #22889")) {
            assertEquals(
                query,
                SearchMatchHint("PR", "#22889 Smaller MCP payloads", listOf(SearchRange(1, 6))),
                scoreThreadSearch(foldSearchQuery(query), subject, NOW)?.explain?.invoke(),
            )
        }
        assertEquals(
            SearchMatchHint("Branch", "cleanup-payloads", listOf(SearchRange(0, 7))),
            scoreThreadSearch("cleanup", subject, NOW)?.explain?.invoke(),
        )
        assertNull(scoreThreadSearch("trim", subject, NOW)?.explain?.invoke())

        for (prefix in listOf("goat", "t3")) {
            val flat = thread("Add search", branch = "$prefix-abcd1234")
            assertNull(scoreThreadSearch(prefix, flat, NOW))
            assertNull(scoreThreadSearch("$prefix connect", flat, NOW))
            assertNotNull(scoreThreadSearch("abcd1234", flat, NOW))
            for (query in listOf("$prefix-abcd", "$prefix-abcd1234 connect", "connect $prefix-abcd1234")) {
                assertNotNull(query, scoreThreadSearch(query, flat.copy(projectTitle = "connect"), NOW))
            }
        }
    }
}
