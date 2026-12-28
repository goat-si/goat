package si.goat.mobile.features.notes

import android.os.Bundle
import android.os.Parcel
import androidx.compose.runtime.saveable.SaverScope
import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * Android ends the app in the background when the state of an activity does not fit one transaction: the call is one way, so it has
 * half of the 1 MB buffer, and text in it takes two bytes a character. A note can have 256 KB (goat2-client-core MAX_NOTE_BODY_BYTES), and the
 * editor holds it twice after a save.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NoteSavedStateSizeTest {
    private fun saved(state: NoteEditorSavedState): Any =
        with(NoteEditorSavedStateSaver) { SaverScope { true }.save(state) }!!

    private fun parcelBytes(saved: Any): Int {
        val parcel = Parcel.obtain()
        try {
            @Suppress("UNCHECKED_CAST")
            parcel.writeBundle(Bundle().apply { putParcelableArrayList("s", null); putSerializable("note", ArrayList(saved as List<Any?>)) })
            return parcel.dataSize()
        } finally {
            parcel.recycle()
        }
    }

    private fun fitsAndComesBackWhole(body: String, snapshot: String) {
        val state = NoteEditorSavedState(body = body, hasSnapshot = true, dirty = true, savedSnapshotBody = snapshot, savedSnapshotStatus = NoteStatus.DOING)

        val saved = saved(state)

        assertTrue("${parcelBytes(saved)} bytes", parcelBytes(saved) < 400_000)
        assertEquals(state, NoteEditorSavedStateSaver.restore(saved))
    }

    @Test
    fun aLongNote() = "Release checklist line\n".repeat(11_000).let { fitsAndComesBackWhole(it, it) }

    /** Letters without any order pack the least. The text went on after the save, so the two differ. */
    @Test
    fun aLongNoteThatHardlyPacks() {
        val random = Random(1)
        val hex = String(CharArray(250_000) { "0123456789abcdef"[random.nextInt(16)] })
        fitsAndComesBackWhole(hex + " more", hex)
    }

    @Test
    fun aLongKoreanNote() {
        val random = Random(2)
        val body = String(CharArray(87_000) { if (it % 5 == 4) ' ' else ('가'.code + random.nextInt(2_350) * 4).toChar() })
        fitsAndComesBackWhole(body + "한", body)
    }
}
