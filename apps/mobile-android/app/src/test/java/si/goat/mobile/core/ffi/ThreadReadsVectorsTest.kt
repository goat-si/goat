package si.goat.mobile.core.ffi

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The cases that Rust, web, iOS and Android share for waiting reads. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadReadsVectorsTest {
    private fun cases(path: String): List<JSONObject> {
        val root = generateSequence(File("").absoluteFile) { it.parentFile }.first { File(it, "crates/goat2-client-core").isDirectory }
        return JSONObject(File(root, path).readText()).getJSONArray("cases").objects().also { assertTrue(it.size >= 6) }
    }

    private fun JSONArray.objects() = (0 until length()).map(::getJSONObject)

    @Test
    fun aWaitingReadShowsAsOnDesktop() {
        val cases = cases("crates/goat2-client-core/tests/fixtures/thread-reads.json")
        val shown = DirectThreadReadsUniFfi.showUnread(
            cases.map { RustThreadNews(it.getBoolean("unread"), it.getLong("appliedSeq"), if (it.isNull("seq")) null else it.getLong("seq")) },
        )
        assertEquals(cases.map { it.getString("name") to it.getBoolean("shown") }, cases.map { it.getString("name") }.zip(shown))
    }
}
