package si.goat.mobile.features.threads.list

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** `layout.sidebarRowSlots` as a phone row reads it (iOS HostMarksAndRowSlotsTests.swift, same cases). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadRowSlotsTest {
    private fun slots(json: String) = ThreadRowSlots.from(JSONObject(json))
    private fun items(slots: ThreadRowSlots?) = slots?.lines?.map { line -> line.parts.map { it.item.wireName + if (it.wraps) ":wrap" else "" } }

    @Test fun theContractsArrangementWithoutDesktopItems() {
        assertEquals(
            listOf(listOf("projectIcon", "projectName", "spacer", "time"), listOf("title:wrap"), listOf("environment", "spacer", "pullRequest", "agents")),
            items(slots("""{"top":["projectIcon","projectName","spacer","time"],"middle":["title:wrap"],"bottom":["environment:wide","spacer","terminals","subagents","pullRequest","issues","agents"],"hidden":["branch:wide"],"keep":[]}""")),
        )
    }

    @Test fun anItemNoLineNamesIsNotDrawnButTheTitleIs() {
        assertEquals(listOf(listOf("title"), listOf("agents")), items(slots("""{"bottom":["agents"]}""")))
        assertEquals(listOf(listOf("time"), listOf("title", "environment")), items(slots("""{"top":["time"],"middle":["environment"],"hidden":["title"]}""")))
        val hidden = checkNotNull(slots("""{"hidden":["title","time","agents","spacer"]}"""))
        assertEquals(listOf(listOf("title", "spacer"), listOf("projectIcon", "projectName", "spacer", "pullRequest", "environment")), items(hidden))
        assertFalse(hidden.draws(ThreadRowSlots.Item.TIME))
        assertTrue(hidden.draws(ThreadRowSlots.Item.PULL_REQUEST))
    }

    @Test fun aKeptLineStaysWhenItIsEmpty() {
        val slots = checkNotNull(slots("""{"top":["title"],"bottom":["issues"],"keep":["bottom","top",3]}"""))
        assertEquals(listOf(false, true), slots.lines.map { it.keepsHeight })
        assertEquals(listOf(listOf("title"), emptyList()), items(slots))
    }

    @Test fun oddShapesMeanToday() {
        assertEquals(listOf(listOf("title", "time")), items(slots("""{"top":["title","title",4,null,"time"]}""")))
        val spacers = slots("""{"top":[${"\"spacer\",".repeat(50)}"title"]}""")
        assertEquals(6, spacers?.lines?.first()?.parts?.count { it.item == ThreadRowSlots.Item.SPACER })
        for (odd in listOf("{}", """{"top":"title"}""", """{"top":["issues"]}""", """{"hidden":["branch"]}""", """{"keep":["middle"]}""")) assertNull(odd, slots(odd))
        for (odd in listOf(null, 3, "x", JSONObject.NULL)) assertNull(ThreadRowSlots.from(odd))
    }
}
