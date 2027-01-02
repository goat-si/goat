package ai.trygoat.bridge.rpc

import android.text.InputType
import ai.trygoat.bridge.FakeImage
import ai.trygoat.bridge.FakeNode
import ai.trygoat.bridge.Rig
import ai.trygoat.bridge.SCREEN
import ai.trygoat.bridge.access.Bounds
import ai.trygoat.bridge.access.WindowKind
import ai.trygoat.bridge.code
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.notify.ReplyResult
import ai.trygoat.bridge.result
import ai.trygoat.bridge.window
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

private const val BANK = "com.kakaobank.channel"

@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
class BridgeRpcDispatcherTest {
    private val field = FakeNode(isEditable = true, isFocused = true, className = "android.widget.EditText")
    private val passwordField = FakeNode(
        text = "hunter2",
        isEditable = true,
        className = "android.widget.EditText",
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
    )

    private fun rigWith(vararg nodes: FakeNode) =
        Rig(listOf(window("com.example.notes", FakeNode(className = "android.widget.FrameLayout", kids = nodes.toList()))))

    private val controlCalls: List<Pair<String, Array<Pair<String, Any>>>> = listOf(
        "observe" to emptyArray(),
        "screenshot" to emptyArray(),
        "tap" to arrayOf("x" to 5, "y" to 500),
        "swipe" to arrayOf("x1" to 5, "y1" to 900, "x2" to 5, "y2" to 500, "durationMs" to 200),
        "type" to arrayOf("text" to "hi"),
        "press" to arrayOf("key" to "home"),
        "open_app" to arrayOf("packageName" to "com.example.notes"),
        "notifications_list" to emptyArray(),
        "notification_reply" to
            arrayOf("key" to "k1", "identityHash" to "00112233aabbccdd", "text" to "hi", "operationId" to "op"),
    )

    @Test
    fun everyOperationIsRefusedWhilePausedOrRevoked() = runTest {
        for ((state, expected) in listOf("pause" to "paused", "revoke_all" to "revoked")) {
            val rig = Rig()
            rig.device.focused = field
            assertTrue(rig.call("control_state", "action" to state).getBoolean("ok"))
            for ((op, params) in controlCalls) assertEquals(op, expected, rig.call(op, *params).code)
            assertTrue(rig.device.log.isEmpty())
            assertTrue(rig.notifications.sent.isEmpty())
            assertTrue(rig.call("health").getBoolean("ok"))
        }
    }

    @Test
    fun aHostCannotLiftAPauseMadeOnThePhone() = runTest {
        val rig = Rig()
        rig.control.pause(Origin.PERSON)
        rig.call("control_state", "action" to "pause")
        val answer = rig.call("control_state", "action" to "resume")
        assertEquals("paused", answer.code)
        assertFalse(answer.getJSONObject("error").getBoolean("retryable"))
        assertTrue(rig.control.snapshot().paused)
        rig.control.resume(Origin.PERSON)
        assertFalse(rig.call("control_state", "action" to "resume").result.getBoolean("paused"))
    }

    @Test
    fun aHostCannotUndoARevoke() = runTest {
        val rig = Rig()
        rig.call("control_state", "action" to "revoke_all")
        assertEquals("revoked", rig.call("control_state", "action" to "resume").code)
    }

    @Test
    fun aPauseDuringTheGlideStopsTheGesture() = runTest {
        val node = FakeNode(isClickable = true)
        for (call in listOf("tap", "swipe", "type")) {
            val rig = rigWith(node, field)
            rig.device.focused = field
            rig.presence.onGlide = { rig.control.pause(Origin.PERSON) }
            val params = controlCalls.first { it.first == call }.second
            assertEquals(call, "paused", rig.call(call, *params).code)
            assertTrue(call, rig.touches.isEmpty())
        }
    }

    @Test
    fun aPauseAndResumeDuringTheGlideStillStopsTheGesture() = runTest {
        val rig = Rig()
        rig.presence.onGlide = {
            rig.control.pause(Origin.PERSON)
            rig.control.resume(Origin.PERSON)
        }
        assertEquals("paused", rig.call("tap", "x" to 5, "y" to 500).code)
        assertTrue(rig.touches.isEmpty())
    }

    @Test
    fun anAppSwitchDuringTheGlideStopsTheGesture() = runTest {
        val rig = Rig()
        rig.presence.onGlide = { rig.device.windows = listOf(window(BANK)) }
        assertEquals("sensitive_app_blocked", rig.call("tap", "x" to 5, "y" to 500).code)
        rig.device.windows = listOf(window("com.example.notes"))
        rig.presence.onGlide = { rig.device.windows = listOf(window("com.example.other")) }
        assertEquals("stale_snapshot", rig.call("tap", "x" to 5, "y" to 500).code)
        assertTrue(rig.touches.isEmpty())
    }

    @Test
    fun aTapOnTheProtectedHalfOfASplitScreenIsRefused() = runTest {
        val rig = Rig(
            listOf(
                window("com.example.notes", bounds = Bounds(0, 0, 1080, 1200)),
                window(BANK, bounds = Bounds(0, 1200, 1080, 2400), active = false, id = 2),
            ),
        )
        assertEquals("sensitive_app_blocked", rig.call("tap", "x" to 5, "y" to 1800).code)
        assertTrue(rig.call("tap", "x" to 5, "y" to 500).getBoolean("ok"))
        assertTrue(rig.call("screenshot").result.getBoolean("secureScreen"))
    }

    @Test
    fun protectedAppsShowNothingAndTakeNothing() = runTest {
        val rig = Rig(listOf(window(BANK, FakeNode(text = "Balance 100"))))
        rig.device.focused = field
        val seen = rig.call("observe").result
        assertTrue(seen.getBoolean("secureScreen"))
        assertEquals(0, seen.getJSONArray("nodes").length())
        assertEquals("", seen.getString("packageName"))
        val picture = rig.call("screenshot").result
        assertTrue(picture.getBoolean("secureScreen"))
        assertFalse(picture.has("dataBase64"))
        assertFalse("capture" in rig.device.log)
        assertFalse(rig.call("health").result.has("activePackage"))
        assertEquals("sensitive_app_blocked", rig.call("tap", "x" to 5, "y" to 500).code)
        assertEquals("sensitive_app_blocked", rig.call("type", "text" to "a").code)
        assertEquals("sensitive_app_blocked", rig.call("press", "key" to "back").code)
        assertTrue(rig.call("press", "key" to "home").getBoolean("ok"))
        assertEquals("sensitive_app_blocked", rig.call("open_app", "packageName" to BANK).code)
    }

    @Test
    fun thePersonCanAllowAnAppButNeverThisAppOrPermissionScreens() = runTest {
        val rig = Rig(listOf(window(BANK, FakeNode(text = "Balance"))))
        rig.allowed = setOf(BANK, "ai.trygoat.bridge", "com.android.permissioncontroller")
        assertFalse(rig.call("observe").result.getBoolean("secureScreen"))
        for (always in listOf("ai.trygoat.bridge", "com.android.permissioncontroller")) {
            rig.device.windows = listOf(window(always))
            assertEquals("sensitive_app_blocked", rig.call("tap", "x" to 5, "y" to 500).code)
        }
    }

    @Test
    fun theNotificationShadeIsProtected() = runTest {
        val shade = window("com.android.systemui", FakeNode(text = "Bank: 100"), WindowKind.SYSTEM, id = 2)
        val rig = Rig(listOf(shade, window("com.example.notes", active = false)))
        assertTrue(rig.call("observe").result.getBoolean("secureScreen"))
        assertEquals("sensitive_app_blocked", rig.call("tap", "x" to 5, "y" to 500).code)
        assertTrue(rig.call("press", "key" to "back").getBoolean("ok"))
    }

    @Test
    fun theStatusBarDoesNotGiveAwayNotificationTitles() = runTest {
        val icon = FakeNode(contentDescription = "Example Bank notification: You received 100", bounds = Bounds(100, 0, 160, 100))
        val bar = window("com.android.systemui", icon, WindowKind.SYSTEM, Bounds(0, 0, 1080, 130), active = false, id = 5)
        val rig = Rig(listOf(bar, window("com.example.notes", FakeNode(text = "Notes"))))
        val seen = rig.call("observe").result
        assertEquals("Notes", seen.getJSONArray("nodes").getJSONObject(0).getString("text"))
        assertFalse(seen.toString().contains("Bank"))
    }

    @Test
    fun homeWorksAlsoWhileTheScreenChanges() = runTest {
        val rig = Rig(listOf(window(null, root = null)))
        assertTrue(rig.call("press", "key" to "home").getBoolean("ok"))
        assertEquals("accessibility_unavailable", rig.call("press", "key" to "back").code)
    }

    @Test
    fun anUnknownWindowIsNeverUsed() = runTest {
        val rig = Rig(listOf(window(null, root = null)))
        assertEquals("accessibility_unavailable", rig.call("observe").code)
        assertEquals("accessibility_unavailable", rig.call("tap", "x" to 5, "y" to 500).code)
        assertEquals("accessibility_unavailable", rig.call("screenshot").code)
    }

    @Test
    fun aLockedPhoneTakesNoInputAndShowsNothing() = runTest {
        val rig = Rig()
        rig.device.locked = true
        rig.device.focused = field
        for (op in listOf("tap", "swipe", "type", "press", "open_app")) {
            assertEquals(op, "device_locked", rig.call(op, *controlCalls.first { it.first == op }.second).code)
        }
        assertTrue(rig.call("observe").result.getBoolean("secureScreen"))
        assertTrue(rig.call("screenshot").result.getBoolean("secureScreen"))
        assertTrue(rig.device.log.isEmpty())
    }

    @Test
    fun passwordFieldsOnlyTakeVaultSecrets() = runTest {
        val rig = rigWith(passwordField)
        val seen = rig.call("observe").result
        val node = seen.getJSONArray("nodes").getJSONObject(0)
        assertTrue(node.getBoolean("passwordField"))
        assertFalse(node.has("text"))
        assertFalse(seen.toString().contains("hunter2"))
        val refused = rig.call("type", "ref" to "@e1", "text" to "guess-4711")
        assertEquals("password_field_protected", refused.code)
        assertFalse(refused.toString().contains("guess-4711"))
        assertNull(rig.device.typed)
        assertTrue(rig.call("type", "ref" to "@e1", "text" to "from-vault", "vaultSecret" to true).getBoolean("ok"))
        assertEquals("from-vault", rig.device.typed)
    }

    @Test
    fun aFieldThatTurnsIntoAPasswordFieldDuringTheGlideIsRefused() = runTest {
        val changing = FakeNode(isEditable = true, className = "android.widget.EditText")
        val rig = rigWith(changing)
        rig.device.focused = changing
        rig.presence.onGlide = { changing.inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD }
        assertEquals("password_field_protected", rig.call("type", "text" to "1234").code)
        assertNull(rig.device.typed)
    }

    @Test
    fun theKeyboardIsNoWayAroundThePasswordRule() = runTest {
        val keyboard = window("com.example.keyboard", kind = WindowKind.INPUT_METHOD, bounds = Bounds(0, 1600, 1080, 2400), active = false, id = 3)
        val rig = Rig(listOf(keyboard, window("com.example.notes")))
        rig.device.focused = passwordField
        assertEquals("password_field_protected", rig.call("tap", "x" to 300, "y" to 1900).code)
        rig.device.focused = FakeNode(isEditable = true, isDataSensitive = true)
        assertEquals("password_field_protected", rig.call("tap", "x" to 300, "y" to 1900).code)
        rig.device.focused = null
        assertEquals("accessibility_unavailable", rig.call("tap", "x" to 300, "y" to 1900).code)
        rig.device.focused = field
        assertTrue(rig.call("tap", "x" to 300, "y" to 1900).getBoolean("ok"))
        rig.call("screenshot")
        assertTrue("suggestions are painted over", keyboard.bounds in rig.device.image.hidden.orEmpty())
    }

    @Test
    fun aTouchThatWouldCoverThePillIsNotSent() = runTest {
        val rig = Rig()
        rig.presence.blocked = true
        for (op in listOf("tap", "swipe")) {
            assertEquals(op, "invalid_params", rig.call(op, *controlCalls.first { it.first == op }.second).code)
        }
        assertTrue(rig.touches.isEmpty())
    }

    @Test
    fun androidSettingsAreProtectedUntilThePersonAllowsThem() = runTest {
        val rig = Rig(listOf(window("com.android.settings", FakeNode(text = "Notification access"))))
        assertEquals("sensitive_app_blocked", rig.call("tap", "x" to 5, "y" to 500).code)
        assertEquals("sensitive_app_blocked", rig.call("open_app", "packageName" to "com.android.settings").code)
        assertTrue(rig.call("observe").result.getBoolean("secureScreen"))
        rig.allowed = setOf("com.android.settings")
        assertTrue(rig.call("tap", "x" to 5, "y" to 500).getBoolean("ok"))
    }

    @Test
    fun aSystemWindowWithoutAnOwnerIsPaintedOver() = runTest {
        val area = Bounds(0, 0, 1080, 400)
        val rig = Rig(listOf(window(null, null, WindowKind.SYSTEM, area, active = false, id = 6), window("com.example.notes")))
        rig.call("screenshot")
        assertTrue(area in rig.device.image.hidden.orEmpty())
    }

    @Test
    fun aVaultSecretIsHiddenWhenItShowsUpLater() = runTest {
        val label = FakeNode(text = "nothing yet")
        val rig = rigWith(field, label)
        rig.device.focused = field
        rig.call("type", "text" to "S3cret!value", "vaultSecret" to true)
        label.text = "You typed S3cret!value here"
        val seen = rig.call("observe").result
        assertFalse(seen.toString().contains("S3cret!value"))
        assertEquals(1, seen.getJSONArray("protectedTextHashes").length())
        rig.call("screenshot")
        assertTrue(label.bounds in rig.device.image.hidden.orEmpty())
    }

    @Test
    fun aScreenshotHidesTheOverlayWaitsAndRestoresIt() = runTest {
        val rig = Rig()
        val before = currentTime
        val answer = rig.call("screenshot").result
        assertEquals(listOf("suppress true", "capture", "suppress false"), rig.device.log)
        assertEquals(BridgeRpcDispatcher.OVERLAY_SETTLE_MS, currentTime - before)
        assertEquals("AQID", answer.getString("dataBase64"))
        assertTrue(rig.device.image.closed)
    }

    @Test
    fun theOverlayComesBackWhenTheCaptureFails() = runTest {
        val rig = Rig()
        rig.device.onCapture = { throw BridgeException(ErrorCode.SCREENSHOT_FAILED, "no") }
        assertEquals("screenshot_failed", rig.call("screenshot").code)
        assertEquals("suppress false", rig.device.log.last())
    }

    @Test
    fun aPhoneWithoutScreenshotsSaysSoBeforeAnythingChanges() = runTest {
        val rig = Rig()
        rig.device.canCapture = false
        val answer = rig.call("screenshot")
        assertEquals("screenshot_unsupported", answer.code)
        assertFalse(answer.getJSONObject("error").getBoolean("retryable"))
        assertTrue(rig.device.log.isEmpty())
        assertEquals("the elements are still there", 1080, rig.call("observe").result.getInt("width"))
    }

    @Test
    fun belowTheBlackScreenOnlyWindowsAreCaptured() = runTest {
        val rig = Rig()
        rig.presence.isScreenCovered = true
        assertEquals("AQID", rig.call("screenshot").result.getString("dataBase64"))
        assertEquals(listOf("capture windows"), rig.device.log)
        rig.device.log.clear()
        rig.device.canCaptureWindows = false
        assertEquals("screen_covered", rig.call("screenshot").code)
        assertTrue(rig.device.log.isEmpty())
    }

    @Test
    fun aProtectedAppStaysHiddenBelowTheBlackScreen() = runTest {
        val rig = Rig()
        rig.presence.isScreenCovered = true
        rig.device.onCapture = { rig.device.windows = listOf(window(BANK)) }
        val answer = rig.call("screenshot").result
        assertTrue(answer.getBoolean("secureScreen"))
        assertFalse(answer.has("dataBase64"))
    }

    @Test
    fun filesObeyPauseRevokeAndLock() = runTest {
        val rig = Rig()
        val file = rig.inbox.add("a.txt", "hi".byteInputStream())
        assertEquals("aGk=", rig.call("file_read", "id" to file.id, "offset" to 0).result.getString("dataBase64"))
        rig.device.locked = true
        assertEquals("device_locked", rig.call("file_list").code)
        rig.device.locked = false
        rig.control.pause(Origin.PERSON)
        for (op in listOf("file_list", "file_read", "file_remove", "file_put")) assertEquals(op, "paused", rig.call(op).code)
        rig.control.resume(Origin.PERSON)
        rig.control.revoke(Origin.PERSON)
        assertEquals("revoked", rig.call("file_list").code)
        assertEquals("nothing was removed", 1, rig.inbox.list().size)
    }

    @Test
    fun aPauseWhileTheLockIsCheckedKeepsTheFiles() = runTest {
        val rig = Rig()
        val file = rig.inbox.add("a.txt", "hi".byteInputStream())
        rig.device.onLockAsked = { rig.control.pause(Origin.PERSON) }
        assertEquals("paused", rig.call("file_remove", "id" to file.id).code)
        assertEquals("nothing was removed", 1, rig.inbox.list().size)
    }

    @Test
    fun aPictureIsDroppedWhenAProtectedAppAppearsOrThePersonPauses() = runTest {
        val switching = Rig()
        switching.device.onCapture = { switching.device.windows = listOf(window(BANK)) }
        val answer = switching.call("screenshot").result
        assertTrue(answer.getBoolean("secureScreen"))
        assertFalse(answer.has("dataBase64"))
        assertTrue(switching.device.image.closed)
        val pausing = Rig()
        pausing.device.onCapture = { pausing.control.pause(Origin.PERSON) }
        assertEquals("paused", pausing.call("screenshot").code)
    }

    @Test
    fun aSecureWindowOrABlankPictureCountsAsSecure() = runTest {
        val secure = Rig(listOf(window("com.example.notes", FakeNode(text = "private"), secure = true)))
        assertTrue(secure.call("screenshot").result.getBoolean("secureScreen"))
        assertEquals(0, secure.call("observe").result.getJSONArray("nodes").length())
        val blank = rigWith(FakeNode(text = "something"))
        blank.device.image = FakeImage(blank = true)
        assertTrue(blank.call("screenshot").result.getBoolean("secureScreen"))
    }

    @Test
    fun aNotificationPopUpIsPaintedOver() = runTest {
        val area = Bounds(0, 0, 1080, 400)
        val popUp = window("com.android.systemui", FakeNode(text = "Your code is 123456"), WindowKind.SYSTEM, area, active = false, id = 4)
        val rig = Rig(listOf(popUp, window("com.example.notes")))
        assertFalse(rig.call("screenshot").result.getBoolean("secureScreen"))
        assertTrue(area in rig.device.image.hidden.orEmpty())
        assertFalse(rig.call("observe").toString().contains("123456"))
    }

    @Test
    fun oldSnapshotsAndGoneElementsAreRefused() = runTest {
        val node = FakeNode(text = "OK", isClickable = true)
        val rig = rigWith(node)
        val first = rig.call("observe").result.getString("snapshotId")
        val second = rig.call("observe").result.getString("snapshotId")
        assertEquals("stale_snapshot", rig.call("tap", "ref" to "@e1", "snapshotId" to first).code)
        assertTrue(rig.call("tap", "ref" to "@e1", "snapshotId" to second).getBoolean("ok"))
        assertEquals("tap 200 350", rig.device.log.last())
        assertEquals("element_not_found", rig.call("tap", "ref" to "@e9").code)
        rig.presence.onGlide = { node.bounds = Bounds(0, 900, 400, 1000) }
        assertEquals("stale_snapshot", rig.call("tap", "ref" to "@e1").code)
        node.gone = true
        assertEquals("stale_snapshot", rig.call("tap", "ref" to "@e1").code)
    }

    @Test
    fun badParametersNeverReachThePhone() = runTest {
        val rig = Rig()
        assertEquals("invalid_params", rig.call("tap", "x" to 5000, "y" to 5).code)
        assertEquals("invalid_params", rig.call("tap", "x" to "5", "y" to 5).code)
        assertEquals("invalid_params", rig.call("tap", "x" to 5).code)
        assertEquals("invalid_params", rig.call("swipe", "x1" to 1, "y1" to 1, "x2" to 1, "y2" to 1, "durationMs" to 60_000).code)
        assertEquals("invalid_params", rig.call("press", "key" to "power").code)
        assertEquals("invalid_params", rig.call("open_app", "packageName" to "com.example.notes", "url" to "intent://x").code)
        assertEquals("app_not_found", rig.call("open_app", "packageName" to "com.example.missing").code)
        assertEquals("unknown_op", rig.call("format_disk").code)
        assertTrue(rig.device.log.isEmpty())
    }

    @Test
    fun aMissingServiceIsReported() = runTest {
        val rig = Rig()
        rig.hasDevice = false
        assertEquals("accessibility_unavailable", rig.call("observe").code)
        assertFalse(rig.call("health").result.getBoolean("accessibilityEnabled"))
    }

    private suspend fun Rig.reply(id: String, text: String = "On my way", identity: String = "00112233aabbccdd"): JSONObject =
        call("notification_reply", "key" to "k1", "identityHash" to identity, "text" to text, "operationId" to id, operationId = id)

    @Test
    fun aReplyGoesOutOnceWithinAMinute() = runTest {
        val rig = Rig()
        assertEquals("sent", rig.reply("op-1").result.getString("status"))
        // The app removed the notification after the reply, and the host asks again.
        val item = rig.notifications.item
        rig.notifications.item = null
        rig.nowMs += 59_999
        val again = rig.reply("op-1").result
        assertEquals("duplicate_suppressed", again.getString("status"))
        assertEquals("updated", again.getString("ack"))
        assertEquals("invalid_params", rig.reply("op-1", text = "Other text").code)
        assertEquals(1, rig.notifications.sent.size)
        rig.nowMs += 1
        rig.notifications.item = item
        assertEquals("sent", rig.reply("op-1").result.getString("status"))
    }

    @Test
    fun aReplyToAnotherConversationIsNotSent() = runTest {
        val rig = Rig()
        assertEquals("conversation_changed", rig.reply("op-2", identity = "ffffffffffffffff").code)
        assertTrue(rig.notifications.sent.isEmpty())
        assertEquals("sent", rig.reply("op-2").result.getString("status"))
    }

    @Test
    fun aReplyThatFailedCanBeTriedAgain() = runTest {
        val rig = Rig()
        val works = rig.notifications.result
        rig.notifications.result = ReplyResult.Failed
        assertEquals("reply_failed", rig.reply("op-3").code)
        rig.notifications.result = works
        assertEquals("sent", rig.reply("op-3").result.getString("status"))
    }

    @Test
    fun aPauseRightBeforeTheSendStopsTheReply() = runTest {
        val rig = Rig()
        rig.notifications.onReply = { rig.control.pause(Origin.PERSON) }
        assertEquals("paused", rig.reply("op-4").code)
        assertTrue(rig.notifications.sent.isEmpty())
    }

    @Test
    fun aPauseWhileTheReplyIsRecordedStopsItAndFreesTheId() = runTest {
        val rig = Rig()
        rig.notifications.onReserved = { rig.control.pause(Origin.PERSON) }
        assertEquals("paused", rig.reply("op-5").code)
        rig.control.resume(Origin.PERSON)
        rig.notifications.onReserved = {}
        assertEquals("sent", rig.reply("op-5").result.getString("status"))
        assertEquals(1, rig.notifications.sent.size)
    }

    @Test
    fun aReplyNeedsOneOperationId() = runTest {
        val rig = Rig()
        val params = arrayOf<Pair<String, Any>>("key" to "k1", "identityHash" to "00112233aabbccdd", "text" to "hi")
        assertEquals("invalid_params", rig.call("notification_reply", *params).code)
        assertEquals("invalid_params", rig.call("notification_reply", *params, "operationId" to "a", operationId = "b").code)
        assertTrue(rig.call("notification_reply", *params, operationId = "only-outside").getBoolean("ok"))
    }

    @Test
    fun aPauseWhileTypingStopsTheText() = runTest {
        val rig = Rig()
        rig.device.focused = field
        rig.device.onBeforeCommit = { rig.control.pause(Origin.PERSON) }
        assertEquals("paused", rig.call("type", "text" to "hi").code)
        assertNull(rig.device.typed)
    }

    @Test
    fun aPauseWhileTheFingerIsDownEndsTheTouchAndSaysThatItMayHaveLanded() = runTest {
        val calls = listOf(
            "tap" to arrayOf<Pair<String, Any>>("x" to 5, "y" to 500),
            "swipe" to arrayOf<Pair<String, Any>>("x1" to 5, "y1" to 900, "x2" to 5, "y2" to 500, "durationMs" to 300),
        )
        for ((call, params) in calls) {
            for (resumed in listOf(false, true)) {
                val rig = Rig()
                rig.device.onTouch = {
                    rig.control.pause(Origin.PERSON)
                    if (resumed) rig.control.resume(Origin.PERSON)
                }
                val answer = rig.call(call, *params)
                assertEquals("gesture_failed", answer.code)
                assertFalse("the host must look first", answer.getJSONObject("error").getBoolean("retryable"))
            }
        }
    }

    @Test
    fun aWebAddressNamesItsAppUnlessThePersonWouldChooseOrTheAppIsProtected() = runTest {
        val rig = Rig()
        suspend fun ask(url: String) = rig.call("resolve_url", "url" to url)
        assertEquals("com.example.notes", ask("https://example.com/a").result.getString("packageName"))
        rig.device.handler = null
        assertEquals("app_not_found", ask("https://example.com").code)
        rig.device.handler = "com.android.settings"
        val refused = ask("https://example.com")
        assertEquals("sensitive_app_blocked", refused.code)
        assertFalse(refused.toString().contains("com.android.settings"))
        for (url in listOf("intent://x", "javascript:alert(1)", "file:///sdcard/x", "https://a b")) {
            assertEquals(url, "invalid_params", ask(url).code)
        }
        rig.control.pause(Origin.PERSON)
        assertEquals("paused", ask("https://example.com").code)
        assertTrue(rig.touches.isEmpty())
    }

    @Test
    fun aListenerAndroidDroppedIsToldFromAccessThatIsOff() = runTest {
        val rig = Rig()
        rig.hasListener = false
        val unbound = rig.call("notifications_list")
        assertEquals("notification_listener_unbound", unbound.code)
        assertTrue(unbound.getJSONObject("error").getBoolean("retryable"))
        assertEquals("notification_listener_unbound", rig.call("health").result.getString("notificationDisconnectReason"))
        rig.notificationsAllowed = false
        val off = rig.call("notifications_list")
        assertEquals("notification_access_unavailable", off.code)
        assertFalse(off.getJSONObject("error").getBoolean("retryable"))
        assertEquals("notification_access_off", rig.call("health").result.getString("notificationDisconnectReason"))
    }

    @Test
    fun healthSaysWhyScreenControlIsAway() = runTest {
        val rig = Rig()
        assertFalse(rig.call("health").result.has("accessibilityDisconnectReason"))
        rig.hasDevice = false
        assertEquals("service_unbound", rig.call("health").result.getString("accessibilityDisconnectReason"))
    }

    @Test
    fun swipesKeepTheirPointsOnTheScreen() = runTest {
        val rig = Rig()
        assertTrue(rig.call("swipe", "x1" to 0, "y1" to 0, "x2" to SCREEN.width - 1, "y2" to SCREEN.height - 1, "durationMs" to 300).getBoolean("ok"))
        assertEquals("invalid_params", rig.call("swipe", "x1" to 0, "y1" to 0, "x2" to SCREEN.width, "y2" to 0, "durationMs" to 300).code)
    }

    @Test
    fun aHoldReachesTheGestureExactlyAndHasALimit() = runTest {
        val rig = Rig()
        val drag = arrayOf<Pair<String, Any>>("x1" to 5, "y1" to 900, "x2" to 5, "y2" to 500, "durationMs" to 300)
        assertTrue(rig.call("swipe", *drag, "holdMs" to 650).getBoolean("ok"))
        assertEquals("hold 650 swipe", rig.device.log.last())
        for (bad in listOf(-1, BridgeRpcDispatcher.MAX_HOLD_MS + 1)) {
            assertEquals("invalid_params", rig.call("swipe", *drag, "holdMs" to bad).code)
        }
        rig.device.onTouch = { rig.control.pause(Origin.PERSON) }
        val ended = rig.call("swipe", *drag, "holdMs" to 650)
        assertEquals("gesture_failed", ended.code)
        assertFalse("a part of it may have landed", ended.getJSONObject("error").getBoolean("retryable"))
    }

    @Test
    fun aMissingServiceSaysWhyItIsAway() = runTest {
        val rig = Rig()
        rig.hasDevice = false
        rig.hasListener = false
        fun JSONObject.why() = getJSONObject("error").optString("disconnectReason")
        assertEquals("service_unbound", rig.call("observe").why())
        assertEquals("notification_listener_unbound", rig.call("notifications_list").why())
        rig.notificationsAllowed = false
        assertEquals("notification_access_off", rig.call("notifications_list").why())
        rig.hasDevice = true
        rig.device.windows = listOf(window(null))
        val changing = rig.call("observe")
        assertEquals("accessibility_unavailable", changing.code)
        assertFalse("the service is there", changing.getJSONObject("error").has("disconnectReason"))
    }

    @Test
    fun pinchAndRotateEnforceBothFingerPathsForProtectedWindowsImeAndPause() = runTest {
        val rig = Rig()
        var recorded: Pair<List<Pair<Int, Int>>, List<Pair<Int, Int>>>? = null
        rig.device.onMultiStroke = { f1, f2, _, fence -> recorded = f1 to f2; !fence.isLost }
        assertTrue(rig.call("pinch", "centerX" to 540, "centerY" to 1200, "scale" to 1.5, "spanPt" to 200, "durationMs" to 250).getBoolean("ok"))
        assertEquals(listOf(440 to 1200, 390 to 1200), listOf(recorded!!.first.first(), recorded!!.first.last()))
        assertEquals(listOf(640 to 1200, 690 to 1200), listOf(recorded!!.second.first(), recorded!!.second.last()))
        assertTrue(rig.call("rotate", "centerX" to 540, "centerY" to 1200, "angleRadians" to Math.PI / 2, "radiusPt" to 100, "durationMs" to 250).getBoolean("ok"))
        assertEquals(640 to 1200, recorded!!.first.first())
        val split = Rig(listOf(window("com.example.notes", bounds = Bounds(0, 0, 650, 2400)), window(BANK, bounds = Bounds(650, 0, 1080, 2400), active = false, id = 2)))
        assertEquals("sensitive_app_blocked", split.call("pinch", "centerX" to 500, "centerY" to 1200, "scale" to 2.0, "spanPt" to 200, "durationMs" to 250).code)
        assertTrue(split.touches.isEmpty())
        val ime = Rig(listOf(window("com.example.keyboard", kind = WindowKind.INPUT_METHOD, bounds = Bounds(0, 1250, 1080, 2400), active = false, id = 3), window("com.example.notes")))
        ime.device.focused = passwordField
        assertEquals("password_field_protected", ime.call("rotate", "centerX" to 540, "centerY" to 1200, "angleRadians" to Math.PI / 2, "radiusPt" to 120, "durationMs" to 250).code)
        assertTrue(ime.touches.isEmpty())
        val pausing = Rig().apply { device.onTouch = { control.pause(Origin.PERSON) } }
        val paused = pausing.call("pinch", "centerX" to 540, "centerY" to 1200, "scale" to 1.5, "durationMs" to 300)
        assertEquals("gesture_failed", paused.code)
        assertFalse(paused.getJSONObject("error").getBoolean("retryable"))
        val bad = Rig()
        assertEquals("invalid_params", bad.call("pinch", "centerX" to 540, "centerY" to 1200, "scale" to 0.0).code)
        assertEquals("invalid_params", bad.call("pinch", "centerX" to 50, "centerY" to 1200, "scale" to 2.0, "spanPt" to 200).code)
        assertEquals("invalid_params", bad.call("rotate", "centerX" to 540, "centerY" to 1200, "angleRadians" to 1.0, "radiusPt" to -10).code)
        assertTrue(bad.touches.isEmpty())
    }
}
