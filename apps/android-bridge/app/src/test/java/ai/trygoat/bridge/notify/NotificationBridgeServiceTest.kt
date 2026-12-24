package ai.trygoat.bridge.notify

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

    @Test
    fun aFixedIntentTakesNoReply() = runTest {
        val item = show(posted("chat-1", PendingIntent.FLAG_IMMUTABLE))
        assertEquals(ReplyResult.Unavailable, send(item))
    }
}
