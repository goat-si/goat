package si.goat.mobile.ui.adaptive.palette

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.palette.MessageMatch
import si.goat.mobile.features.adaptive.palette.RankMessageMatchesOptions
import si.goat.mobile.features.adaptive.palette.RankableMessageMatch
import si.goat.mobile.features.adaptive.palette.SearchRange
import si.goat.mobile.features.adaptive.palette.ThreadOpenStats
import si.goat.mobile.features.adaptive.palette.ThreadSearchPick
import si.goat.mobile.features.adaptive.palette.ThreadSearchSubject
import si.goat.mobile.features.adaptive.palette.findSearchTokenRanges
import si.goat.mobile.features.adaptive.palette.messageMatcher
import si.goat.mobile.features.adaptive.palette.messagePhrase
import si.goat.mobile.features.adaptive.palette.messageSearchTokens
import si.goat.mobile.features.adaptive.palette.rankMessageMatches

/**
 * Unit tests for message match ranking, snippet token range highlighting, and message grading.
 *
 * Ported from `packages/shared/src/paletteSearch.test.ts:487-569, 690-833`.
 */
class PaletteSearchMessagesTest {

    private companion object {
        const val NOW: Long = 1_792_713_600_000L
        const val DAY: Long = 24L * 60L * 60L * 1000L
    }

    private data class TestMessageMatch(
        val key: String,
        override val quality: Double? = null,
        override val hits: Int? = null,
        override val messageCreatedAt: String? = null,
    ) : RankableMessageMatch

    private fun thread(
        title: String,
        activityAt: Long? = NOW - 30L * DAY,
        opens: ThreadOpenStats? = null,
    ): ThreadSearchSubject = ThreadSearchSubject(
        title = title,
        activityAt = activityAt,
        opens = opens,
    )

    private fun scoreMessageMatch(text: String, query: String): MessageMatch? =
        messageMatcher(query)(text)

    @Test
    fun rankMessageMatchesMergesEnvironmentsByWordPickQualityAndUse() {
        val subjects = mapOf(
            "a-word" to thread("A word"),
            "a-word-2" to thread("A word too"),
            "b-prefix" to thread("B prefix"),
            "b-recent" to thread("B recent", activityAt = NOW),
            "b-picked" to thread(
                "B picked",
                opens = ThreadOpenStats(
                    openedAt = NOW - DAY,
                    score = 1.0,
                    picks = listOf(ThreadSearchPick("needle", NOW - DAY)),
                ),
            ),
        )
        val matches = listOf(
            TestMessageMatch("a-word", quality = 1.0),
            TestMessageMatch("a-word-2", quality = 1.0),
            TestMessageMatch("b-prefix", quality = 0.8),
            TestMessageMatch("b-recent", quality = 1.0),
            TestMessageMatch("b-picked", quality = 0.8),
        )
        assertEquals(
            listOf("b-picked", "b-recent", "a-word", "a-word-2", "b-prefix"),
            rankMessageMatches(matches, { subjects[it.key] }, "needle", NOW).map { it.key },
        )

        val titled = subjects + ("c-titled" to thread("Needle cleanup"))
        val filtered = rankMessageMatches(
            listOf(TestMessageMatch("c-titled", quality = 1.0)) + matches,
            { titled[it.key] },
            "needle",
            NOW,
            RankMessageMatchesOptions(withoutTitleMatches = true),
        ).map { it.key }
        assertFalse(filtered.contains("c-titled"))
    }

    @Test
    fun rankMessageMatchesPrefersRepeatedHitsAndKeepsMidWordBelowWordMatches() {
        val hitSubjects = mapOf(
            "mention" to thread(
                "Mention",
                activityAt = NOW - 3L * DAY,
                opens = ThreadOpenStats(openedAt = NOW, score = 1.0),
            ),
            "about" to thread("About it", activityAt = NOW - 48L * DAY),
        )
        val hitMatches = listOf(
            TestMessageMatch("mention", quality = 1.0, hits = 1),
            TestMessageMatch("about", quality = 1.0, hits = 21),
        )
        assertEquals(
            listOf("about", "mention"),
            rankMessageMatches(hitMatches, { hitSubjects[it.key] }, "tailscale", NOW).map { it.key },
        )

        val busy = thread(
            "Busy",
            activityAt = NOW,
            opens = ThreadOpenStats(openedAt = NOW, score = 20.0),
        )
        val wordSubjects = mapOf("busy" to busy, "quiet" to thread("Quiet"))
        val wordMatches = listOf(
            TestMessageMatch("busy", quality = 0.3),
            TestMessageMatch("quiet", quality = 1.0),
        )
        assertEquals(
            listOf("quiet", "busy"),
            rankMessageMatches(wordMatches, { wordSubjects[it.key] }, "rust", NOW).map { it.key },
        )
    }

    @Test
    fun findSearchTokenRangesHandlesAccentsDottedIAndWordStarts() {
        assertEquals(
            listOf(SearchRange(3, 7), SearchRange(8, 14)),
            findSearchTokenRanges("Le Caf\u00E9 r\u00E9sum\u00E9 ci", "CAFE resume ci"),
        )
        assertEquals(
            listOf(SearchRange(8, 16)),
            findSearchTokenRanges("\u0130, then \u0130stanbul guide", "\u0130stanbul"),
        )
        assertEquals(
            listOf(SearchRange(7, 10)),
            findSearchTokenRanges(
                "\u0926\u093F\u0932\u094D\u0932\u0940 \u092E\u0947\u0902 \u092E\u094C\u0938\u092E \u092E\u0947\u0930\u093E",
                "\u092E\u0947\u0902",
            ),
        )
        for (query in listOf("ist \u0130st", "\u0130st ist")) {
            assertEquals(
                query,
                listOf(SearchRange(1, 4), SearchRange(9, 12)),
                findSearchTokenRanges("list and \u0130st", query),
            )
        }
        assertEquals(
            listOf(SearchRange(14, 17)),
            findSearchTokenRanges("drafts, enableFTS", "fts"),
        )
        assertEquals(
            listOf(SearchRange(13, 16)),
            findSearchTokenRanges("Open handlers.ts", ".ts"),
        )
        assertEquals(emptyList<SearchRange>(), findSearchTokenRanges("Fix sidebar", "\u00B4\u00B4\u00B4"))
    }

    @Test
    fun messageMatcherEnforcesWordStartsPhrasesNearSpansAndHexRuns() {
        val longText = "Saved the drafts. ${"More notes. ".repeat(40)}Then enableFTS and Enable FTS."
        val fts = scoreMessageMatch(longText, "fts")
        assertNotNull(fts)
        assertEquals(1.0, fts!!.quality, 1e-9)
        assertTrue(longText.substring(fts.offset).startsWith("FTS and"))

        assertNull(scoreMessageMatch("saved two drafts", "fts"))
        assertNull(scoreMessageMatch("Fix sidebar", "\u00B4\u00B4\u00B4"))
        assertEquals(MessageMatch(0.3, 4), scoreMessageMatch("We trust the build", "rust"))
        assertEquals(MessageMatch(1.0, 0), scoreMessageMatch("Rust and trust", "rust"))
        assertEquals(MessageMatch(1.0, 8), scoreMessageMatch("Use the sidebar", "\"sidebar\""))

        val cases = listOf(
            Triple("model mode mode", "mode", MessageMatch(1.0, 6)),
            Triple("xmode model models", "mode", MessageMatch(0.8, 6)),
            Triple("model models", "mode", MessageMatch(0.8, 0)),
            Triple("xmode ymode", "mode", MessageMatch(0.3, 1)),
            Triple("mode mode", "mode", MessageMatch(1.0, 0)),
            Triple("fts fts", "fts", MessageMatch(1.0, 0)),
            Triple("the theme", "he", null),
            Triple("he theme", "he", MessageMatch(1.0, 0)),
            Triple("notes", "", MessageMatch(1.0, 0)),
            Triple("", "notes", null),
            Triple("same same same", "same same", MessageMatch(1.25, 0)),
            Triple("7cafe52bb8 cafe cafe", "cafe", MessageMatch(1.0, 11)),
            Triple("7cafe52bb8 7cafe52bb8", "7cafe52", MessageMatch(1.0, 0)),
            Triple("\u660E\u5929\u90E8\u7F72\u90E8\u7F72\u5230\u751F\u4EA7\u73AF\u5883", "\u90E8\u7F72", MessageMatch(1.0, 2)),
            Triple("gannet\u2019s gannet's", "gannet's", MessageMatch(1.0, 9)),
            Triple("gannet's gannet\u2019s", "gannet\u2019s", MessageMatch(1.0, 0)),
        )
        for ((text, query, expected) in cases) {
            assertEquals("$query in $text", expected, scoreMessageMatch(text, query))
        }

        val together = "Run the tests, then vp run dev to check"
        assertEquals(
            MessageMatch(1.25, together.indexOf("vp run dev")),
            scoreMessageMatch(together, "vp run dev"),
        )
        assertEquals(1.1, scoreMessageMatch("dev notes: vp is slow, run it", "vp run dev")!!.quality, 1e-9)
        val far = "run the tests. ${"More notes. ".repeat(10)}Then dev mode, then vp"
        assertEquals(1.0, scoreMessageMatch(far, "vp run dev")!!.quality, 1e-9)
        assertEquals(1.25, scoreMessageMatch("I don\u2019t know why", "don't know")!!.quality, 1e-9)
        assertEquals(1.25, scoreMessageMatch("Le Caf\u00E9 open late", "cafe open")!!.quality, 1e-9)
        assertEquals(1.25, scoreMessageMatch("The cafe open late", "caf\u00E9 open")!!.quality, 1e-9)

        val phrase = "The plan. ${"More notes. ".repeat(10)}Since the last fix, the sidebar works"
        assertEquals(phrase.indexOf("fix,"), scoreMessageMatch(phrase, "fix the sidebar")!!.offset)
        val apart = "The lakebed app. ${"Notes. ".repeat(30)}Lakebed page perf is slow"
        assertTrue(apart.substring(scoreMessageMatch(apart, "lakebed perf")!!.offset).startsWith("Lakebed page"))
        val prefix = "fix ${"unrelated words ".repeat(40)}prefix has CI"
        assertEquals(0, scoreMessageMatch(prefix, "fix ci")!!.offset)

        assertNull(scoreMessageMatch("see commit 7cafe52bb8", "cafe"))
        assertEquals(MessageMatch(1.0, 11), scoreMessageMatch("see commit 7cafe52bb8", "7cafe52"))
        assertEquals(1.0, scoreMessageMatch("7cafe52bb8, then the cafe", "cafe")!!.quality, 1e-9)

        assertEquals(0.8, scoreMessageMatch("model settings", "mode")!!.quality, 1e-9)
        assertEquals(MessageMatch(1.0, 18), scoreMessageMatch("The model and the mode switch", "mode"))
        assertEquals(1.0, scoreMessageMatch("v12rc build", "rc")!!.quality, 1e-9)
        assertEquals(0.8, scoreMessageMatch("Fix the CLIAdapter state", "ada")!!.quality, 1e-9)

        assertNull(scoreMessageMatch("Switch off the connection", "switch on"))
        assertNull(scoreMessageMatch("Upgrade pnpm 512 today", "pnpm 12"))
        assertEquals(1.0, scoreMessageMatch("Upgrade to pnpm12 today", "pnpm 12")!!.quality, 1e-9)
        assertEquals(1.0, scoreMessageMatch("Fix circle rendering", "fix ci")!!.quality, 1e-9)
        assertEquals(1.25, scoreMessageMatch("Fix CI failures", "fix ci")!!.quality, 1e-9)
        assertEquals(1.0, scoreMessageMatch("Upgrade pnpm 123 today", "pnpm 12")!!.quality, 1e-9)
        assertEquals(1.0, scoreMessageMatch("Rename the file to index.ts", ".ts")!!.quality, 1e-9)
    }

    @Test
    fun messageMatcherFindsWordsThroughCaseAccentsAndDottedCapitalI() {
        assertEquals(15, scoreMessageMatch("This addresses R\u00E9sum\u00E9 indexing", "res")!!.offset)
        assertEquals(MessageMatch(1.0, 3), scoreMessageMatch("Le CAF\u00C9 ouvert", "cafe"))
        assertEquals(MessageMatch(1.0, 24), scoreMessageMatch("The cafeteria, then the Caf\u00E9", "cafe"))
        assertEquals(MessageMatch(1.0, 16), scoreMessageMatch("I presume this. R\u00E9sum\u00E9 indexing", "resume"))
        assertEquals(2, scoreMessageMatch("\u660E\u5929\u90E8\u7F72\u5230\u751F\u4EA7\u73AF\u5883", "\u90E8\u7F72")!!.offset)
        assertEquals(12, scoreMessageMatch("Properties: ti\u1EBFng Vi\u1EC7t support", "tie")!!.offset)
        assertEquals(12, scoreMessageMatch("Properties: tie\u0301ng support", "tie")!!.offset)

        assertEquals(9, scoreMessageMatch("\u0130 Enable fts and model", "fts")!!.offset)
        assertEquals(1.0, scoreMessageMatch("\u0130 Enable fts and model", "model")!!.quality, 1e-9)
        assertEquals(MessageMatch(1.0, 8), scoreMessageMatch("Trip to \u0130stanbul", "\u0130stanbul"))

        val accentedCases = listOf(
            Triple("\u0130 cafeteria Caf\u00E9 CAF\u00C9", "cafe", MessageMatch(1.0, 12)),
            Triple("Caf\u00E9 cafe", "cafe", MessageMatch(1.0, 5)),
            Triple("\u0130 Caf\u00E9 Caf\u00E9", "caf\u00E9", MessageMatch(1.0, 2)),
            Triple("\u0130 R\u00E9sum\u00E9 R\u00E9sum\u00E9", "resume", MessageMatch(1.0, 2)),
            Triple("\u0130 r\u00E9sum\u00E9prefix r\u00E9sum\u00E9", "resume", MessageMatch(1.0, 15)),
        )
        for ((text, query, expected) in accentedCases) {
            assertEquals("$query in $text", expected, scoreMessageMatch(text, query))
        }
    }

    @Test
    fun messageSearchTokensAndMessagePhraseHandleCjkAndSingleWordQueries() {
        val tokens = messageSearchTokens("\"fix ui \uBA54\uBAA8\"")
        assertEquals(listOf("fix", "\uBA54\uBAA8"), tokens.long)
        assertEquals(listOf("ui"), tokens.short)
        assertEquals(listOf("fix", "ui", "\uBA54\uBAA8"), tokens.words)

        assertNull(messagePhrase("single"))
        val phrase = messagePhrase("fix   sidebar")
        assertNotNull(phrase)
        assertTrue(phrase!!.containsMatchIn("Please FIX\tSidebar now"))
        assertFalse(phrase.containsMatchIn("prefix sidebarx"))
    }
}
