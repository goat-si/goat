package si.goat.mobile.core

import java.io.File
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectTerminalErgonomicsUniFfi
import si.goat.mobile.core.ffi.RustTerminalBarKey
import si.goat.mobile.features.devtools.terminal.TerminalBarAction
import si.goat.mobile.features.devtools.terminal.TerminalHostPlatform
import si.goat.mobile.features.devtools.terminal.terminalKeyBarActions

/**
 * Replays crates/goat2-client-ffi/tests/fixtures/terminal-ergonomics.json, as tests/terminal_ergonomics.rs does. With the Rust
 * library in the build this checks the bindings. Without it, it holds the stand-in to the same answers.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class TerminalErgonomicsVectorsTest {
    private val rust = DirectTerminalErgonomicsUniFfi
    private val vectors: JSONObject = generateSequence(File(System.getProperty("user.dir") ?: ".").canonicalFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-ffi/tests/fixtures/terminal-ergonomics.json") }.first { it.isFile }.let { JSONObject(it.readText()) }

    private fun JSONArray.objects() = List(length(), ::getJSONObject)
    private fun keys(bar: JSONObject) = bar.getJSONArray("keys").objects().map { RustTerminalBarKey(it.getString("id"), if (it.isNull("bytes")) null else it.getString("bytes")) }

    @Test
    fun theKeyBarHasTheCoresKeysInItsOrder() = vectors.getJSONArray("keyBars").objects().forEach { bar ->
        assertEquals(keys(bar), rust.keyBar(bar.getBoolean("isMac")))
    }

    @Test
    fun everyKeyIsOnTheBarAndSendsItsBytes() = vectors.getJSONArray("keyBars").objects().forEach { bar ->
        val actions = terminalKeyBarActions(if (bar.getBoolean("isMac")) TerminalHostPlatform.MAC else TerminalHostPlatform.LINUX)
        assertEquals(keys(bar).map { it.bytes }, actions.map { (it as? TerminalBarAction.Send)?.key?.sequence })
    }

    @Test
    fun aPinchLeadsToTheCoresSize() {
        vectors.getJSONArray("pinches").objects().forEach {
            assertEquals(it.toString(), it.getDouble("size"), rust.pinchFontSize(it.getDouble("start"), it.getDouble("scale")), 0.0)
        }
        assertEquals(12.0, rust.pinchFontSize(12.0, Double.NaN), 0.0)
        assertEquals(12.0, rust.pinchFontSize(12.0, Double.POSITIVE_INFINITY), 0.0)
        assertEquals(6.0, rust.pinchFontSize(Double.NaN, 1.0), 0.0)
    }
}
