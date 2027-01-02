package ai.trygoat.bridge.rpc

import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.access.Bounds
import ai.trygoat.bridge.pairing.BridgeProof
import ai.trygoat.bridge.pairing.PairingLink
import ai.trygoat.bridge.files.ShareInbox
import ai.trygoat.bridge.result
import ai.trygoat.bridge.window
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import java.io.File

/** Runs the shared fixture files through the real parser and dispatcher. */
@RunWith(RobolectricTestRunner::class)
class WireFixtureTest {
    private fun fixture(name: String) = JSONObject(File(System.getProperty("bridge.fixtures"), name).readText())

    private fun JSONArray?.strings(): Set<String> =
        if (this == null) emptySet() else (0 until length()).map(::getString).toSet()

    private fun checkKeys(where: String, actual: JSONObject, required: JSONArray, optional: JSONArray?) {
        val keys = actual.keys().asSequence().toSet()
        assertEquals("$where misses keys", emptySet<String>(), required.strings() - keys)
        assertEquals("$where has unknown keys", emptySet<String>(), keys - required.strings() - optional.strings())
    }

    @Test
    fun everyOperationAnswersAsTheFixtureSays() = runTest {
        val button = FakeNode(text = "OK", isClickable = true)
        val field = FakeNode(isEditable = true, isFocused = true, bounds = Bounds(0, 500, 900, 600))
        val rig = Rig(listOf(window("com.example.notes", FakeNode(kids = listOf(button, field)))))
        val shared = rig.inbox.add("shared.txt", "shared".byteInputStream()).id
        val cases = fixture("operations.json").getJSONArray("cases")
        val seen = HashSet<String>()
        for (index in 0 until cases.length()) {
            val case = cases.getJSONObject(index)
            val name = case.getString("name")
            val request = BridgeWire.parse(case.getJSONObject("request").toString().replace("\$file", shared))
            seen += request.op
            val answer = JSONObject(rig.dispatcher.dispatch(request, "s1"))
            assertEquals(name, request.id, answer.getString("id"))
            val error = case.optJSONObject("error")
            assertEquals("$name: $answer", error == null, answer.getBoolean("ok"))
            if (error != null) {
                assertEquals(name, error.getString("code"), answer.getJSONObject("error").getString("code"))
                assertEquals(name, error.getBoolean("retryable"), answer.getJSONObject("error").getBoolean("retryable"))
                continue
            }
            val result = answer.getJSONObject("result")
            case.optJSONObject("result")?.let { assertEquals(name, it.toString(), result.toString()) }
            case.optJSONArray("resultKeys")?.let { checkKeys(name, result, it, case.optJSONArray("optionalKeys")) }
            case.optJSONArray("nodeKeys")?.let {
                val node = result.getJSONArray("nodes").getJSONObject(0)
                checkKeys("$name node", node, it, case.optJSONArray("optionalNodeKeys"))
                checkKeys("$name bounds", node.getJSONObject("bounds"), case.getJSONArray("boundsKeys"), null)
            }
            case.optJSONArray("fileKeys")?.let { checkKeys("$name item", result.getJSONArray("files").getJSONObject(0), it, null) }
            case.optJSONArray("notificationKeys")?.let {
                val item = result.getJSONArray("notifications").getJSONObject(0)
                checkKeys("$name item", item, it, case.optJSONArray("optionalNotificationKeys"))
            }
        }
        assertEquals(18, seen.size)
    }

    @Test
    fun anActionOfANotificationAnswersAsTheFixtureSays() = runTest {
        val fixture = fixture("notification-actions.json")
        val rig = Rig().apply { notifications.offer() }
        val action = rig.call("notifications_list").result.getJSONArray("notifications").getJSONObject(0).getJSONArray("actions").getJSONObject(0)
        checkKeys("action", action, fixture.getJSONArray("actionKeys"), null)
        val cases = fixture.getJSONArray("cases")
        for (index in 0 until cases.length()) {
            val case = cases.getJSONObject(index)
            val name = case.getString("name")
            val wire = case.getJSONObject("request").toString().replace("\$actionKey", action.getString("actionKey"))
            val answer = JSONObject(rig.dispatcher.dispatch(BridgeWire.parse(wire), "s1"))
            case.optJSONObject("result")?.let { assertEquals(name, it.toString(), answer.getJSONObject("result").toString()) }
            case.optJSONObject("error")?.let {
                assertEquals(name, it.getString("code"), answer.getJSONObject("error").getString("code"))
                assertEquals(name, it.getBoolean("retryable"), answer.getJSONObject("error").getBoolean("retryable"))
            }
        }
    }

    @Test
    fun theErrorCodesMatchTheFixture() {
        val codes = fixture("errors.json").getJSONObject("codes")
        val expected = codes.keys().asSequence().associateWith(codes::getBoolean)
        assertEquals(expected, ErrorCode.entries.associate { it.wire to it.retryable })
    }

    @Test
    fun theLimitsMatchTheFixture() {
        val limits = fixture("operations.json").getJSONObject("limits")
        assertEquals(BridgeProtocol.MAX_FRAME_BYTES, limits.getInt("maxFrameBytes"))
        assertEquals(BridgeProtocol.MAX_REQUEST_CHARS, limits.getInt("maxRequestChars"))
        assertEquals(BridgeProtocol.MAX_SCREENSHOT_BYTES, limits.getInt("maxScreenshotBytes"))
        assertEquals(BridgeRpcDispatcher.MAX_SWIPE_MS, limits.getInt("maxSwipeMs"))
        assertEquals(BridgeRpcDispatcher.MAX_HOLD_MS, limits.getInt("maxHoldMs"))
        assertEquals(ShareInbox.MAX_FILE_BYTES, limits.getLong("maxFileBytes"))
        assertEquals(FileOperations.MAX_PUT_BYTES, limits.getInt("maxFilePutBytes"))
        assertEquals(FileOperations.MAX_READ_BYTES, limits.getInt("maxFileReadBytes"))
    }

    @Test
    fun theHandshakeMatchesTheFixture() {
        val vector = fixture("handshake.json")
        val token = vector.getString("token")
        val device = vector.getString("deviceId")
        val nonce = vector.getString("nonce")
        assertEquals(vector.getString("deviceProof"), BridgeProof.device(token, device, nonce))
        assertEquals(vector.getString("hostProof"), BridgeProof.host(token, device, nonce))
        val link = PairingLink.parse(vector.getString("pairingCode"), allowLoopback = false)!!
        assertEquals(token, link.token)
        assertTrue(link.endpoint.endsWith(vector.getString("path")))
        assertEquals(BridgeProtocol.PATH, vector.getString("path"))
        assertEquals(BridgeProtocol.PEN_SERVICE, vector.getString("penService"))
    }

    @Test
    fun bracketsInsideAStringDoNotHideDeepNesting() {
        val text = "[\"" + "]".repeat(120_000) + "\"," + "[".repeat(120_000)
        val error = runCatching { BridgeWire.parse(text) }.exceptionOrNull()
        assertEquals(ErrorCode.INVALID_REQUEST, (error as BridgeException).code)
    }

    @Test
    fun badRequestsKeepTheirIdWhenThereIsOne() {
        val noOp = runCatching { BridgeWire.parse("""{"id":"r1"}""") }.exceptionOrNull() as InvalidRequest
        assertEquals("r1", noOp.id)
        for (text in listOf("", "[]", "{", "{}", """{"id":5,"op":"health"}""", "[".repeat(100_000), " ".repeat(300_000))) {
            val error = runCatching { BridgeWire.parse(text) }.exceptionOrNull() as BridgeException
            assertEquals(ErrorCode.INVALID_REQUEST, error.code)
        }
    }
}

