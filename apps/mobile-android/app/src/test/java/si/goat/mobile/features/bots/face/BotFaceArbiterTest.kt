package si.goat.mobile.features.bots.face

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Test

class BotFaceArbiterTest {
    private class Face(val name: String, val log: MutableList<String>) : BotFaceArbiter.Face {
        override fun onMotionGranted() { log += "$name moves" }
        override fun onMotionTaken() { log += "$name stops" }
        override fun toString() = name
    }

    private val log = ArrayList<String>()
    private val arbiter = BotFaceArbiter()
    private fun face(name: String) = Face(name, log)

    @Test fun oneFaceMovesAndTheLastOneStopsFirst() {
        val a = face("a")
        val b = face("b")
        arbiter.claim(a, BotFaceState.IDLE, BotFacePlace.LIST, null)
        arbiter.claim(b, BotFaceState.WORKING, BotFacePlace.LIST, null)
        assertEquals(listOf("a moves", "a stops", "b moves"), log)
        arbiter.release(b)
        assertSame(a, arbiter.owner)
        arbiter.release(a)
        assertNull(arbiter.owner)
    }

    @Test fun workBeatsAttentionAndAttentionBeatsRestWhateverThePlace() {
        val idle = face("idle")
        val waiting = face("waiting")
        val working = face("working")
        arbiter.claim(working, BotFaceState.WORKING, BotFacePlace.LIST, 1)
        arbiter.claim(waiting, BotFaceState.WAITING, BotFacePlace.HEADER, 5)
        arbiter.claim(idle, BotFaceState.IDLE, BotFacePlace.HERO, 9)
        assertSame(working, arbiter.owner)
        arbiter.release(working)
        assertSame(waiting, arbiter.owner)
        arbiter.release(waiting)
        assertSame(idle, arbiter.owner)
    }

    @Test fun thePlaceDecidesBetweenEqualStatesThenTheNewestWorkThenTheNewestClaim() {
        val row = face("row")
        val header = face("header")
        arbiter.claim(header, BotFaceState.WORKING, BotFacePlace.HEADER, 1)
        arbiter.claim(row, BotFaceState.WORKING, BotFacePlace.LIST, 9)
        assertSame(header, arbiter.owner)
        arbiter.release(header)

        val newer = face("newer")
        val untimed = face("untimed")
        arbiter.claim(newer, BotFaceState.WORKING, BotFacePlace.LIST, 10)
        arbiter.claim(untimed, BotFaceState.WORKING, BotFacePlace.LIST, null)
        assertSame(newer, arbiter.owner)

        val last = face("last")
        arbiter.claim(last, BotFaceState.WORKING, BotFacePlace.LIST, 10)
        assertSame(last, arbiter.owner)
    }

    @Test fun askingAgainForTheSameDoesNotTakeTheMotionBack() {
        val a = face("a")
        val b = face("b")
        arbiter.claim(a, BotFaceState.IDLE, BotFacePlace.LIST, null)
        arbiter.claim(b, BotFaceState.IDLE, BotFacePlace.LIST, null)
        arbiter.claim(a, BotFaceState.IDLE, BotFacePlace.LIST, null)
        assertSame(b, arbiter.owner)
    }

    @Test fun anEditorPreviewMovesOverEverythingButTheFaceUnderAFinger() {
        val working = face("working")
        val preview = face("preview")
        arbiter.claim(preview, BotFaceState.IDLE, BotFacePlace.PREVIEW, null)
        arbiter.claim(working, BotFaceState.WORKING, BotFacePlace.HERO, 9)
        assertSame(preview, arbiter.owner)
        arbiter.touch(working)
        assertSame(working, arbiter.owner)
        arbiter.endTouch(working)
        assertSame(preview, arbiter.owner)
    }

    @Test fun aTouchedFaceThatLeavesGivesTheMotionBack() {
        val working = face("working")
        val touched = face("touched")
        arbiter.claim(working, BotFaceState.WORKING, BotFacePlace.LIST, 9)
        arbiter.claim(touched, BotFaceState.IDLE, BotFacePlace.LIST, null)
        arbiter.touch(touched)
        arbiter.release(touched)
        assertSame(working, arbiter.owner)
    }
}
