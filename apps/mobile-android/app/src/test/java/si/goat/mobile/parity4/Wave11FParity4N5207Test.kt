package si.goat.mobile.parity4

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.R
import si.goat.mobile.features.conversationfind.ConversationFindEntry
import si.goat.mobile.features.conversationfind.ConversationFindState
import si.goat.mobile.features.conversationfind.ConversationFindSurface
import si.goat.mobile.features.conversationfind.FIND_CHAT_PLACEHOLDER
import si.goat.mobile.features.conversationfind.FIND_SEARCH_HISTORY_LABEL
import si.goat.mobile.features.conversationfind.FIND_THREAD_PLACEHOLDER
import si.goat.mobile.features.conversationfind.findConversationMatches
import si.goat.mobile.features.conversationfind.findPlaceholder
import si.goat.mobile.features.conversationfind.findSearchHistoryLabel
import si.goat.mobile.features.conversationfind.resolveFindDisplayIndex
import si.goat.mobile.features.wave11f.Wave11FText
import java.io.File

/**
 * Wave 11F parity pass 4 regression tests for N5-207 (ConversationFindBar RN parity).
 * RN truth: apps/mobile/src/features/conversation-find/ConversationFindBar.tsx:108-123,154-170,227-237
 * and ConversationFind.tsx:73,180.
 */
class Wave11FParity4N5207Test {

    private fun readFindBarSource(): String {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/features/conversationfind/ConversationFindBar.kt"),
            File("app/src/main/java/si/goat/mobile/features/conversationfind/ConversationFindBar.kt"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/features/conversationfind/ConversationFindBar.kt"),
        )
        val file = candidates.firstOrNull { it.isFile }
            ?: error("ConversationFindBar.kt not found from ${File(".").absolutePath}")
        return file.readText()
    }

    @Test
    fun n5_207_autoFocusUsesFocusRequesterOnOpen() {
        val source = readFindBarSource()
        assertTrue("Expected FocusRequester in ConversationFindBar.kt", source.contains("FocusRequester"))
        assertTrue("Expected .focusRequester(...) modifier on query field", source.contains(".focusRequester("))
        assertTrue("Expected requestFocus() call when bar opens", source.contains(".requestFocus()"))
    }

    @Test
    fun n5_207_placeholderParamReplacesHardcodedFindInThread() {
        val source = readFindBarSource()
        assertTrue("Expected placeholder: String parameter on ConversationFindBar", source.contains("placeholder: String"))
        assertFalse(
            "ConversationFindBar must not hardcode contentDescription = \"Find in thread\"",
            source.contains("contentDescription = \"Find in thread\""),
        )
        assertFalse(
            "ConversationFindBar must not hardcode placeholder text = \"Find in thread\"",
            source.contains("text = \"Find in thread\""),
        )
        assertEquals(Wave11FText.Res(R.string.w11f_find_in_thread), FIND_THREAD_PLACEHOLDER)
        assertEquals(Wave11FText.Res(R.string.w11f_find_in_chat), FIND_CHAT_PLACEHOLDER)
        assertEquals(Wave11FText.Res(R.string.w11f_find_in_thread), findPlaceholder(ConversationFindSurface.THREAD))
        assertEquals(Wave11FText.Res(R.string.w11f_find_in_chat), findPlaceholder(ConversationFindSurface.CHAT))
    }

    @Test
    fun n5_207_inlineClearButtonRemovedToMatchRn() {
        val source = readFindBarSource()
        assertFalse("RN ConversationFindBar has no inline Cancel clear icon", source.contains("Icons.Rounded.Cancel"))
        assertFalse("RN ConversationFindBar has no Clear search query button", source.contains("Clear search query"))
    }

    @Test
    fun n5_207_historyActionUsesSearchHistoryLabel() {
        val source = readFindBarSource()
        assertFalse("History button must not render truncated label \"History\"", source.contains("text = \"History\""))
        assertTrue(
            "History button must use findSearchHistoryLabel()",
            source.contains("findSearchHistoryLabel()"),
        )
        assertEquals(Wave11FText.Res(R.string.w11f_find_search_history), FIND_SEARCH_HISTORY_LABEL)
        assertEquals(Wave11FText.Res(R.string.w11f_find_search_history), findSearchHistoryLabel())
    }

    @Test
    fun n5_207_autoRevealKeyedOnSettledQueryAndMatchAvailability() {
        val source = readFindBarSource()
        assertTrue(
            "Auto-reveal LaunchedEffect must key on settledQuery and hasMatches",
            source.contains("state.settledQuery") && source.contains("hasMatches") && source.contains("resolveAutoReveal("),
        )
    }

    @Test
    fun n5_207_autoRevealFiresOnceWhenLoadOlderBringsFirstMatchesAndIgnoresLaterStreams() {
        // RN ConversationFindBar.test.tsx:176-188
        val initialEntries = listOf(ConversationFindEntry("m9", "nothing yet"))
        val typed = ConversationFindState().withQuery("find")
        // Unsettled while typing: never auto-reveals.
        val whileTyping = typed.resolveAutoReveal(
            findConversationMatches(listOf(ConversationFindEntry("m1", "an old find")), "find"),
        )
        assertNull(whileTyping.match)

        // Settled with no matches: nothing revealed and revealedQuery stays null.
        val settledEmpty = typed.settle(findConversationMatches(initialEntries, "find"))
        val emptyReveal = settledEmpty.resolveAutoReveal(emptyList())
        assertNull(emptyReveal.match)
        assertNull(emptyReveal.state.revealedQuery)

        // Load older prepends matching messages for the same settled query -> reveals newest loaded match once.
        val afterLoadOlder = listOf(
            ConversationFindEntry("m0", "earliest find"),
            ConversationFindEntry("m1", "an old find"),
            ConversationFindEntry("m9", "nothing yet"),
        )
        val loadedMatches = findConversationMatches(afterLoadOlder, settledEmpty.settledQuery)
        val firstReveal = emptyReveal.state.resolveAutoReveal(loadedMatches)
        assertNotNull(firstReveal.match)
        assertEquals("m1", firstReveal.match?.entryId)
        assertEquals(0, firstReveal.match?.occurrence)
        assertEquals(1, firstReveal.state.index)
        assertEquals("find", firstReveal.state.revealedQuery)

        // More matching messages streaming in later must NOT re-reveal.
        val afterStreaming = afterLoadOlder + ConversationFindEntry("m10", "a new find streams in")
        val streamedMatches = findConversationMatches(afterStreaming, firstReveal.state.settledQuery)
        val secondReveal = firstReveal.state.resolveAutoReveal(streamedMatches)
        assertNull(secondReveal.match)
        assertEquals("find", secondReveal.state.revealedQuery)
    }

    @Test
    fun n5_207_autoRevealSkippedWhenOpenedOnStartEntryIdAndResumesAfterEdit() {
        // RN ConversationFindBar.tsx:111-112: history hit jump moves the conversation itself.
        val entries = listOf(
            ConversationFindEntry("m1", "find here"),
            ConversationFindEntry("m3", "find again"),
        )
        val matches = findConversationMatches(entries, "find")
        val openedFromHit = ConversationFindState(
            query = "find",
            settledQuery = "find",
            startEntryId = "m1",
        )
        val hitReveal = openedFromHit.resolveAutoReveal(matches)
        assertNull("Auto-reveal must skip when startEntryId != null", hitReveal.match)
        assertEquals(0, hitReveal.state.index)
        assertEquals("find", hitReveal.state.revealedQuery)

        // Editing the query clears startEntryId; settling the new query auto-reveals its newest match.
        val edited = hitReveal.state.withQuery("again")
        assertNull(edited.startEntryId)
        val newMatches = findConversationMatches(entries, "again")
        val settledNew = edited.settle(newMatches)
        val newReveal = settledNew.resolveAutoReveal(newMatches)
        assertEquals("m3", newReveal.match?.entryId)
        assertEquals("again", newReveal.state.revealedQuery)
    }

    @Test
    fun n5_207_blankSettleResetsRevealedQueryAndDisplayIndexTracksLoadedMatches() {
        val entries = listOf(
            ConversationFindEntry("m1", "find one"),
            ConversationFindEntry("m2", "find two"),
        )
        val matches = findConversationMatches(entries, "find")
        val initial = ConversationFindState(query = "find", settledQuery = "find")
        val first = initial.resolveAutoReveal(matches)
        assertEquals("m2", first.match?.entryId)

        // Clearing to blank and settling resets revealedQuery so re-entering "find" reveals again.
        val blankSettled = first.state.withQuery("   ").settle(emptyList())
        assertNull(blankSettled.revealedQuery)
        assertNull(blankSettled.resolveAutoReveal(matches).match)

        val researched = blankSettled.withQuery("find").settle(matches)
        val revealedAgain = researched.resolveAutoReveal(matches)
        assertEquals("m2", revealedAgain.match?.entryId)

        // resolveFindDisplayIndex selects startEntryId if present, else newest match, or clamped manual index.
        assertEquals(0, resolveFindDisplayIndex(ConversationFindState(startEntryId = "m1"), matches))
        assertEquals(1, resolveFindDisplayIndex(ConversationFindState(startEntryId = "missing"), matches))
        assertEquals(1, resolveFindDisplayIndex(ConversationFindState(), matches))
        assertEquals(0, resolveFindDisplayIndex(ConversationFindState(index = 0, manual = true), matches))
        assertEquals(1, resolveFindDisplayIndex(ConversationFindState(index = 9, manual = true), matches))
        assertEquals(0, resolveFindDisplayIndex(ConversationFindState(index = 1, manual = true), emptyList()))
    }
}
