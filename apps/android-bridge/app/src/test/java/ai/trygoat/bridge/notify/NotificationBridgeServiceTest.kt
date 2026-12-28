package ai.trygoat.bridge.notify

import android.app.KeyguardManager
import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Looper
import android.os.Process
import android.service.notification.StatusBarNotification
import androidx.test.core.app.ApplicationProvider
import ai.trygoat.bridge.BridgeApplication
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** The real service with a real PendingIntent and the notification list of Robolectric. */
@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(application = BridgeApplication::class)
class NotificationBridgeServiceTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val service = Robolectric.buildService(NotificationBridgeService::class.java).create().get()
    private val received = ArrayList<String?>()
    private val order = ArrayList<String>()

    @Before
    fun listen() {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                received += RemoteInput.getResultsFromIntent(intent)?.getCharSequence("reply")?.toString()
            }
        }
        context.registerReceiver(receiver, IntentFilter("test.REPLY"), Context.RECEIVER_NOT_EXPORTED)
    }

    private fun posted(chat: String, flags: Int = PendingIntent.FLAG_MUTABLE): StatusBarNotification {
        val target = PendingIntent.getBroadcast(context, 1, Intent("test.REPLY").setPackage(context.packageName), flags)
        val action = Notification.Action.Builder(null, "Reply", target).addRemoteInput(RemoteInput.Builder("reply").build()).build()
        val notification = Notification.Builder(context, "c").setContentTitle(chat).setShortcutId(chat).addAction(action).build()
        return StatusBarNotification("com.example.chat", "com.example.chat", 1, null, 10_000, 0, 0, notification, Process.myUserHandle(), 5)
    }

    private fun show(notification: StatusBarNotification): NotificationItem {
        shadowOf(service).addActiveNotification(notification)
        return service.find(notification.key)!!
    }

    private suspend fun send(item: NotificationItem, reserve: () -> Unit = {}, check: () -> Unit = {}) =
        service.reply(item.key, item.identityHash, "On my way", reserve, check)

    @Test
    fun theReplyReachesTheAppAndItsUpdateIsTheAcknowledgement() = runTest {
        val notification = posted("chat-1")
        val item = show(notification)
        val answer = async { send(item, { order += "reserve" }, { order += "check" }) }
        runCurrent()
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(listOf<String?>("On my way"), received)
        assertEquals(listOf("reserve", "check"), order)
        service.onNotificationPosted(notification)
        assertEquals(ReplyAck.UPDATED, (answer.await() as ReplyResult.Sent).ack)
    }

    @Test
    fun aRemovedNotificationAndSilenceAreToldApart() = runTest {
        val notification = posted("chat-1")
        val item = show(notification)
        val removed = async { send(item) }
        runCurrent()
        service.onNotificationRemoved(notification)
        assertEquals(ReplyAck.REMOVED, (removed.await() as ReplyResult.Sent).ack)
        assertEquals(ReplyAck.NONE, (send(item) as ReplyResult.Sent).ack)
        assertEquals(2000L, testScheduler.currentTime)
    }

    @Test
    fun nothingIsSentWhenTheNotificationMovesToAnotherChat() = runTest {
        val item = show(posted("chat-1"))
        val answer = send(item, reserve = {
            service.cancelAllNotifications()
            shadowOf(service).addActiveNotification(posted("chat-2"))
        })
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(ReplyResult.ConversationChanged, answer)
        assertTrue(received.isEmpty())
    }

    private var presses = 0

    /** A chat with a reply and other buttons. The apps of the buttons are named, because this test runs inside the protected app. */
    private fun withButtons(text: String = "Hi", creator: String = "com.example.chat", postedAt: Long = 5, only: List<Notification.Action> = emptyList()): StatusBarNotification {
        val reply = posted("chat-1").notification.actions.single()
        val buttons = only.ifEmpty { listOf(button("Mark as read", creator)) }
        val notification = Notification.Builder(context, "c").setContentTitle("Kim").setContentText(text).setShortcutId("chat-1").addAction(reply)
            .apply { buttons.forEach(::addAction) }.build()
        return StatusBarNotification("com.example.chat", "com.example.chat", 1, null, 10_000, 0, 0, notification, Process.myUserHandle(), postedAt)
    }

    private fun button(title: String, creator: String = "com.example.chat", opensScreen: Boolean = false, locked: Boolean = false): Notification.Action {
        // Each button has a PendingIntent of its own, or they would share the name of their maker.
        val intent = Intent("test.PRESS").setPackage(context.packageName).addCategory(creator)
        val target = if (opensScreen) {
            PendingIntent.getActivity(context, 3, intent, PendingIntent.FLAG_IMMUTABLE)
        } else {
            PendingIntent.getBroadcast(context, 2, intent, PendingIntent.FLAG_IMMUTABLE)
        }
        shadowOf(target).setCreatorPackage(creator)
        return Notification.Action.Builder(null, title, target).setAuthenticationRequired(locked).build()
    }

    private fun NotificationItem.press(at: Int = 0) = ActionTarget("s1", key, packageName, actions[at].index, contentHash)

    private fun countPresses() {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                presses++
            }
        }
        context.registerReceiver(receiver, IntentFilter("test.PRESS").apply { addCategory("com.example.chat") }, Context.RECEIVER_NOT_EXPORTED)
    }

    private fun replaceWith(next: StatusBarNotification) {
        service.cancelAllNotifications()
        shadowOf(service).addActiveNotification(next)
    }

    @Test
    fun aButtonReachesTheApp() = runTest {
        countPresses()
        val notification = withButtons()
        val item = show(notification)
        assertEquals(listOf("Mark as read"), item.actions.map { it.title })
        assertEquals("the reply counts too", 1, item.actions.single().index)
        val answer = async { service.act(item.press(), { order += "reserve" }, { order += "check" }) }
        runCurrent()
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(1, presses)
        assertEquals(listOf("reserve", "check"), order)
        service.onNotificationRemoved(notification)
        assertEquals(ReplyAck.REMOVED, (answer.await() as ActionResult.Sent).ack)
    }

    @Test
    fun onlyPlainButtonsOfAppsThatAreNotProtectedAreOffered() {
        val item = show(withButtons(only = listOf(button("Open", opensScreen = true), button("Pay", creator = "com.kakaobank.channel"), button("Your code 482913"))))
        assertEquals(1, item.actions.size)
        assertFalse(item.actions.single().title.contains("482913"))
    }

    @Test
    fun aNotificationThatChangesBeforeTheSendTakesNoPress() = runTest {
        countPresses()
        val changes = mapOf<String, () -> Unit>(
            "other text" to { replaceWith(withButtons(text = "Delete everything?")) },
            "posted again" to { replaceWith(withButtons(postedAt = 6)) },
            "gone" to { service.cancelAllNotifications() },
        )
        for ((name, change) in changes) {
            replaceWith(withButtons())
            val item = service.items().single()
            assertEquals(name, ActionResult.Changed, service.act(item.press(), change) {})
        }
        replaceWith(withButtons())
        val item = service.items().single()
        val runtime = (context.applicationContext as BridgeApplication).runtime
        assertEquals(ActionResult.Blocked, service.act(item.press(), { runtime.setAppAllowed("com.example.chat", false) }) {})
        shadowOf(Looper.getMainLooper()).idle()
        assertEquals(0, presses)
    }

    @Test
    fun aButtonForAnUnlockedPhoneWaitsForThePerson() = runTest {
        val item = show(withButtons(only = listOf(button("Delete", locked = true))))
        shadowOf(context.getSystemService(KeyguardManager::class.java)).setIsDeviceLocked(true)
        assertEquals(ActionResult.NeedsUnlock, service.act(item.press(), {}, {}))
    }

    @Test
    fun aFixedIntentTakesNoReply() = runTest {
        val item = show(posted("chat-1", PendingIntent.FLAG_IMMUTABLE))
        assertEquals(ReplyResult.Unavailable, send(item))
    }
}
