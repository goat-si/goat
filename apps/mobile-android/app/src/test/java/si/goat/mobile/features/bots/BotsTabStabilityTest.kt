package si.goat.mobile.features.bots

import android.content.res.Configuration
import java.util.Locale
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.LiveGoatBotHostRefusals.Kind
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLink
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.tab.pinnedBotRowKey
import si.goat.mobile.features.bots.tab.pinnedBotRows
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.M4CResult

/** The Bots tab with a heavy chat (beta report 2026-12-26): live updates, roster keys and a Hub that cannot take a message. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class BotsTabStabilityTest {
    // ---- Live updates of a chat ----

    /** A chat whose every refresh rebuilds all of its rows, as a long one does. */
    private class LongChat : GoatBotFullService by PreviewGoatBotFullService() {
        val updates = MutableSharedFlow<Unit>(extraBufferCapacity = 512)
        val firstRefresh = CompletableDeferred<Unit>()
        var refreshes = 0

        override fun observeUpdates(): Flow<Unit> = updates
        override fun observeLink(): Flow<GoatBotLink> = MutableStateFlow(GoatBotLink(isForeground = true, connection = 1L))
        override suspend fun loadSavedSnapshot(): GoatBotFullSnapshot? = null
        override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(GoatBotFullFixtures.snapshot())
        override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> {
            refreshes += 1
            if (refreshes == 1) firstRefresh.await()
            return M4CResult.Success(GoatBotFullFixtures.snapshot())
        }
    }

    @Test
    fun aBurstOfLiveUpdatesRebuildsTheChatOnceMore() = runTest {
        Dispatchers.setMain(StandardTestDispatcher(testScheduler))
        try {
            val service = LongChat()
            val chat = GoatBotFullViewModel(service)
            chat.load()
            runCurrent()
            // A reply that streams sends an update for every few words while the first rebuild still runs.
            repeat(200) { assertTrue(service.updates.tryEmit(Unit)) }
            runCurrent()
            service.firstRefresh.complete(Unit)
            runCurrent()
            assertTrue("Rebuilt ${service.refreshes} times for one burst", service.refreshes in 1..3)
        } finally {
            Dispatchers.resetMain()
        }
    }

    // ---- The pinned bots ----

    @Test
    fun pinnedRowsKeepTheirOwnKeysWhateverTheBotIdsHoldIn() {
        // Six pinned bots go in two rows of three. Joined with commas, both rows read "a,b,c,d".
        val pinned = listOf("a", "b", "c,d", "a,b", "c", "d").map { BotRosterEntry(id = it, name = it) }
        val rows = pinnedBotRows(pinned)
        assertEquals(2, rows.size)
        val keys = rows.map(::pinnedBotRowKey)
        assertEquals("A LazyColumn throws on a key it already used: $keys", keys.size, keys.toSet().size)
    }

    // ---- A Hub that cannot take a message ----

    /** The host's exact sentences (goat2-host-core bot admission, FIX-HOST-BRAIN-FENCED-STALE-LOCK). */
    private val hubSentences = linkedMapOf(
        "The Hub is moving to another computer. Try again when the transfer ends." to Kind.MOVING,
        "The Hub is unavailable: it did not confirm that this computer may answer. Keep your computers online and retry." to Kind.UNREACHABLE,
        "The Hub is locked on this computer: its bots stay frozen until it finishes joining. Keep your computers online and retry." to Kind.LOCKED,
        "The Hub could not accept this message. Check the connection and retry." to Kind.BUSY,
    )

    @Test
    fun eachHubSentenceHasItsOwnKind() {
        hubSentences.forEach { (sentence, kind) -> assertEquals(sentence, kind, LiveGoatBotHostRefusals.kind("failed_precondition", sentence)) }
        // The outbox passes on the sentence without its code.
        hubSentences.forEach { (sentence, kind) -> assertEquals(sentence, kind, LiveGoatBotHostRefusals.kind(null, sentence)) }
        assertEquals(Kind.BUSY, LiveGoatBotHostRefusals.kind("brain_fenced", "Host rejected 'send_input' (code brain_fenced)."))
        assertEquals(
            Kind.BUSY,
            LiveGoatBotHostRefusals.kind("failed_precondition", "not sent: this machine does not hold the Pool's brain; mac-studio answers for the Pool's main bot now"),
        )
        // The wording before #7483 still reads the same way.
        assertEquals(Kind.UNREACHABLE, LiveGoatBotHostRefusals.kind("failed_precondition", "The Hub is unavailable: this computer is not connected to it. Check the connection and retry."))
    }

    @Test
    fun aMovingOrLockedHubThatIsNotAvailableIsAHubRefusal() {
        val moving = "The Hub is moving to another computer. Try again when the transfer ends."
        val locked = "The Hub is locked on this computer: its bots stay frozen until it finishes joining. Keep your computers online and retry."
        // Reason not_available goes on the wire as code unavailable; a client that gets the reason sees not_available.
        for (code in listOf("not_available", "unavailable")) {
            assertEquals(code, Kind.MOVING, LiveGoatBotHostRefusals.kind(code, moving))
            assertEquals(code, Kind.LOCKED, LiveGoatBotHostRefusals.kind(code, locked))
            assertNull("Without the Hub's words it is another error", LiveGoatBotHostRefusals.kind(code, "bots are not enabled on this host"))
            assertNull(LiveGoatBotHostRefusals.kind(code, "proactive bot is not running"))
        }
    }

    @Test
    fun otherRefusalsKeepTheHostsWords() {
        assertNull(LiveGoatBotHostRefusals.kind("failed_precondition", "This host runs an older GOAT 2; update it to manage settings on Studio."))
        assertNull(LiveGoatBotHostRefusals.kind("permission_denied", "The Hub is moving to another computer. Try again when the transfer ends."))
        val other = LiveGoatBotHostRefusals.failure(CoreValueResult.Failure("Pair this device again.", errorCode = "unauthenticated"))
        assertEquals("Pair this device again.", other.error.message)
    }

    @Test
    fun aHubRefusalThatSaysTheComputerIsAwayStaysAnOfflineError() {
        val sentence = hubSentences.keys.first()
        val away = LiveGoatBotHostRefusals.failure(CoreValueResult.Failure(sentence, isUnavailable = true, errorCode = "failed_precondition"), resources(Locale.ENGLISH))
        assertTrue("${away.error}", away.error is si.goat.mobile.features.settings.M4CServiceError.Offline)
        val refused = LiveGoatBotHostRefusals.failure(CoreValueResult.Failure(sentence, errorCode = "failed_precondition"), resources(Locale.ENGLISH))
        assertTrue("${refused.error}", refused.error is si.goat.mobile.features.settings.M4CServiceError.ValidationFailed)
    }

    @Test
    fun eachHubSentenceReadsInEnglish() {
        val texts = hubSentences.mapValues { (sentence, _) ->
            LiveGoatBotHostRefusals.failure(CoreValueResult.Failure(sentence, errorCode = "failed_precondition"), resources(Locale.ENGLISH)).error.message
        }
        assertEquals(
            listOf(
                "Your bots are moving to another main computer, so this message wasn't sent. Try again when the move ends.",
                "The computer you're connected to can't reach the main computer, so this message wasn't sent. Check the connection and try again.",
                "The main computer is locked until the computer you're connected to finishes joining it, so this message wasn't sent. Keep your computers online and try again.",
                "The main computer couldn't take this message right now, so it wasn't sent. Check the connection and try again.",
            ),
            texts.values.toList(),
        )
        // Without the app's resources the same words show.
        hubSentences.values.forEach { kind -> assertEquals(LiveGoatBotHostRefusals.text(kind, resources(Locale.ENGLISH)), LiveGoatBotHostRefusals.text(kind, resources = null)) }
    }

    @Test
    fun eachHubSentenceReadsInKorean() {
        val texts = hubSentences.keys.map { sentence ->
            LiveGoatBotHostRefusals.failure(CoreValueResult.Failure(sentence, errorCode = "failed_precondition"), resources(Locale.KOREAN)).error.message
        }
        assertEquals(
            listOf(
                "봇이 다른 메인 기기로 옮겨 가는 중이라 메시지를 보내지 못했어요. 옮기기가 끝나면 다시 보내 주세요.",
                "연결된 기기가 메인 기기에 닿지 못해 메시지를 보내지 못했어요. 연결을 확인하고 다시 보내 주세요.",
                "연결된 기기가 메인 기기에 합류를 마칠 때까지 메인 기기가 잠겨 있어 메시지를 보내지 못했어요. 기기들을 온라인으로 두고 다시 보내 주세요.",
                "메인 기기가 지금 이 메시지를 받지 못해 보내지 못했어요. 연결을 확인하고 다시 보내 주세요.",
            ),
            texts,
        )
        assertTrue("No host words or codes: $texts", texts.none { "Hub" in it || "_" in it || "failed" in it })
    }

    private fun resources(locale: Locale): android.content.res.Resources {
        val base = RuntimeEnvironment.getApplication()
        val config = Configuration(base.resources.configuration).apply { setLocale(locale) }
        return base.createConfigurationContext(config).resources
    }
}
