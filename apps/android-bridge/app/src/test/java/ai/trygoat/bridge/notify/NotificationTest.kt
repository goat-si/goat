package ai.trygoat.bridge.notify

import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.Context
import android.content.Intent
import android.os.Process
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import androidx.core.app.Person
import androidx.test.core.app.ApplicationProvider
import ai.trygoat.bridge.access.SensitivePackageGuard
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class NotificationTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val hashes = KeyedHash(ByteArray(32) { 1 })
    private val matcher = ProtectedTextMatcher(hashes)
    private val guard = SensitivePackageGuard("ai.trygoat.bridge") { emptySet() }
    private val reader = NotificationReader(guard, matcher, hashes)

    private fun posted(notification: Notification, app: String = "com.example.chat") =
        StatusBarNotification(app, app, 1, null, 10_000, 0, 0, notification, Process.myUserHandle(), 77L)

    private fun builder(title: String = "Kim", text: String = "Hello") =
        NotificationCompat.Builder(context, "c").setSmallIcon(1).setContentTitle(title).setContentText(text)

    private fun chat(room: String?, vararg messages: Pair<String, String>): Notification {
        val style = NotificationCompat.MessagingStyle(Person.Builder().setName("Me").build())
        if (room != null) style.setConversationTitle(room).setGroupConversation(true)
        messages.forEachIndexed { index, (from, text) ->
            style.addMessage(text, index.toLong(), Person.Builder().setName(from).build())
        }
        return NotificationCompat.Builder(context, "c").setSmallIcon(1).setStyle(style).build()
    }

    @Test
    fun protectedAppsAndNoiseAreLeftOut() {
        assertNull(reader.read(posted(builder().build(), "com.kakaobank.channel")))
        assertNull(reader.read(posted(builder().setProgress(100, 20, false).build())))
        assertNull(reader.read(posted(builder().setProgress(0, 0, true).build())))
        assertNull(reader.read(posted(builder().setGroup("g").setGroupSummary(true).build())))
        assertEquals("Hello", reader.read(posted(builder().build()))?.text)
    }

    @Test
    fun aChatShowsItsLastMessageAndKeepsItsIdentityWhenAnotherPersonWrites() {
        val first = reader.read(posted(chat("Team", "Kim" to "one")))!!
        val second = reader.read(posted(chat("Team", "Kim" to "one", "Lee" to "two")))!!
        assertEquals("two", second.text)
        assertEquals("Team", second.conversationTitle)
        assertEquals(first.identityHash, second.identityHash)
        assertNotEquals(first.identityHash, reader.read(posted(chat("Other", "Kim" to "one")))!!.identityHash)
        assertNotEquals(first.identityHash, reader.read(posted(chat("Team", "Kim" to "one"), "com.example.mail"))!!.identityHash)
    }

    @Test
    fun theSameContentIsOneEvent() {
        val filter = NotificationEventFilter()
        fun item(vararg messages: Pair<String, String>) = reader.read(posted(chat("Team", *messages)))!!
        assertTrue(filter.isNew(item("Kim" to "one")))
        assertFalse(filter.isNew(item("Kim" to "one")))
        assertTrue(filter.isNew(item("Kim" to "one", "Kim" to "two")))
        filter.forget(item("Kim" to "one").key)
        assertTrue(filter.isNew(item("Kim" to "one", "Kim" to "two")))
    }

    @Test
    fun aReplyNeedsAFreeTextAction() {
        val intent = PendingIntent.getBroadcast(context, 0, Intent("reply"), PendingIntent.FLAG_MUTABLE)
        fun action(free: Boolean) = Notification.Action.Builder(null, "Reply", intent)
            .addRemoteInput(RemoteInput.Builder("text").setAllowFreeFormInput(free).build()).build()
        fun notification(action: Notification.Action) =
            Notification.Builder(context, "c").setContentTitle("Kim").addAction(action).build()
        assertTrue(reader.read(posted(notification(action(true))))!!.canReply)
        assertFalse(reader.read(posted(notification(action(false))))!!.canReply)
    }

    @Test
    fun aNotificationThatNamesNoConversationTakesNoReply() {
        // Android 15 empties the title of notifications it considers sensitive. Two chats would then look the same.
        val intent = PendingIntent.getBroadcast(context, 0, Intent("reply"), PendingIntent.FLAG_MUTABLE)
        val action = Notification.Action.Builder(null, "Reply", intent).addRemoteInput(RemoteInput.Builder("text").build()).build()
        fun notification(title: String, shortcut: String?) =
            Notification.Builder(context, "c").setContentTitle(title).setShortcutId(shortcut).addAction(action).build()
        assertFalse(reader.read(posted(notification("", null)))!!.canReply)
        assertNull(reader.identity(posted(notification(" ", null))))
        assertTrue(reader.read(posted(notification("", "chat-1")))!!.canReply)
        assertNotEquals(reader.identity(posted(notification("", "chat-1"))), reader.identity(posted(notification("", "chat-2"))))
    }

    @Test
    fun aCodeIsHiddenWhenTheWordsAreInTheTitle() {
        for (code in listOf("123456", "482 913", "G-482913", "Use 4829 now")) {
            val item = reader.read(posted(builder("Your verification code", code).build()))!!
            assertFalse(code, item.text!!.contains(Regex("\\d{3}")))
        }
        assertEquals("123456", reader.read(posted(builder("Ticket", "123456").build()))!!.text)
    }

    @Test
    fun koreanCodeWordsAreKnown() {
        // OTP, confirmation, PIN and approval number.
        for (words in listOf("OTP\uBC88\uD638", "\uD655\uC778\uBC88\uD638", "PIN\uBC88\uD638", "\uC2B9\uC778\uBC88\uD638")) {
            assertEquals(words, ProtectedTextMatcher.MASK, reader.read(posted(builder(words, "123456").build()))!!.text)
            assertFalse(words, matcher.scan("$words 123456").text.contains("123456"))
        }
    }

    @Test
    fun ordinaryPagesThatMentionCodeStayReadable() {
        val page = "The source code of this project was first published in 2026. ".repeat(6)
        assertEquals(page, matcher.scan(page).text)
        val elsewhere = ProtectedTextMatcher.CodeWords.ELSEWHERE_ON_SCREEN
        assertEquals("Model SM-G991N in stock", matcher.scan("Model SM-G991N in stock", elsewhere).text)
        assertEquals(ProtectedTextMatcher.MASK, matcher.scan("G-482913", elsewhere).text)
    }

    @Test
    fun theIdentityCannotBeGuessedWithoutTheKeyOfThePhone() {
        val other = NotificationReader(guard, matcher, KeyedHash(ByteArray(32) { 2 }))
        val notification = posted(builder("Your code is 482913").build())
        assertNotEquals(reader.identity(notification), other.identity(notification))
        assertEquals(16, reader.identity(notification)!!.length)
    }

    @Test
    fun codesCardsAndVaultTextAreHidden() {
        val hidden = listOf(
            "Your verification code is 482913" to "482913",
            "[Web] \uC778\uC99D\uBC88\uD638 482913 \uC785\uB2C8\uB2E4" to "482913",
            "Use code 4829 to sign in" to "4829",
            "G-482913 is your login code" to "482913",
            "Card 4111 1111 1111 1111 was used" to "4111 1111",
        )
        for ((text, secret) in hidden) {
            val scan = matcher.scan(text)
            assertFalse(text, scan.text.contains(secret))
            assertTrue(text, scan.hashes.isNotEmpty())
        }
        for (text in listOf("Meet at 10:30 in room 204", "Order 48291333 has shipped", "2026-12-24")) {
            assertEquals(text, matcher.scan(text).text)
        }
        matcher.rememberSecret("p@ss word")
        assertEquals("is " + ProtectedTextMatcher.MASK + "!", matcher.scan("is p@ss word!").text)
        assertNotEquals(matcher.scan("code 111111").hashes, matcher.scan("code 222222").hashes)
        assertEquals("Your verification code is " + ProtectedTextMatcher.MASK, reader.read(posted(builder(text = hidden[0].first).build()))!!.text)
    }
}

