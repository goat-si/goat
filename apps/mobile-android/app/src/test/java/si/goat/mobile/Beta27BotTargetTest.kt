package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotSuggestionRow
import si.goat.mobile.features.bots.chat.GoatBotTriggerBot
import si.goat.mobile.features.bots.chat.GoatBotTriggerEngine
import si.goat.mobile.features.bots.chat.GoatBotTriggerSources
import si.goat.mobile.features.bots.chat.GoatBotTypedAddress
import si.goat.mobile.features.bots.chat.buildBotSendContextRecords
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord

/** Which bot a typed or picked "@name" writes to. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta27BotTargetTest {
    private val bots = listOf(
        GoatBotTriggerBot("main", "GOAT", sessionThreadId = "thr_goat"),
        GoatBotTriggerBot("ops", "Ops", sessionThreadId = "thr_ops"),
        GoatBotTriggerBot("shuffle", "셔플", sessionThreadId = "thr_shuffle"),
    )

    private fun typed(text: String, roster: List<GoatBotTriggerBot> = bots, own: String = "shuffle") =
        GoatBotTriggerEngine.readTypedBotAddress(text, roster, own)

    private fun botOf(text: String, roster: List<GoatBotTriggerBot> = bots) = (typed(text, roster) as? GoatBotTypedAddress.Bot)?.let { it.target.botId to it.text }

    @Test
    fun koreanEndingsStillWriteToTheBot() {
        for (name in listOf("에게", "한테", "께")) for (more in listOf("", "만", "도", "는")) {
            assertEquals("@GOAT$name$more", "main" to "배포 확인해줘", botOf("@GOAT$name$more 배포 확인해줘"))
        }
        assertEquals("main" to "확인해줘", botOf("@goat에게, 확인해줘"))
        assertEquals("shuffle" to "안녕", (typed("@셔플한테 안녕", own = "main") as GoatBotTypedAddress.Bot).let { it.target.botId to it.text })
        assertEquals("ops" to "hello", botOf("@Ops hello"))
    }

    @Test
    fun aBotsWholeNameWinsOverItsEnding() {
        val named = bots + GoatBotTriggerBot("gift", "GOAT에게")
        assertEquals("gift" to "안녕", botOf("@GOAT에게 안녕", named))
        assertEquals("gift" to "안녕", botOf("@GOAT에게한테 안녕", named))
        assertEquals("main" to "안녕", botOf("@GOAT한테 안녕", named))
    }

    @Test
    fun fromABotIsNotToABot() {
        for (ending in listOf("에게서", "한테서")) {
            assertEquals("@GOAT$ending", GoatBotTypedAddress.None, typed("@GOAT$ending 받은 내용 정리해줘"))
        }
        assertTrue(typed("@ghost에게 안녕") is GoatBotTypedAddress.Unknown)
        assertTrue(typed("@ghost에게서 온 거") is GoatBotTypedAddress.Unknown)
    }

    @Test
    fun aNameSeveralBotsHaveIsNotGuessed() {
        val twins = bots + GoatBotTriggerBot("ops2", "Ops")
        assertEquals(GoatBotTypedAddress.Ambiguous("@Ops에게"), typed("@Ops에게 배포", twins))
        assertEquals("ops2" to "배포", botOf("@ops2 배포", twins))
        assertEquals("night" to "배포", botOf("@Ops Night에게 배포", twins + GoatBotTriggerBot("night", "Ops Night")))
    }

    @Test
    fun writingToThisChatsOwnBotIsAnOrdinaryMessage() {
        assertEquals(GoatBotTypedAddress.None, typed("@셔플에게 안녕"))
    }

    private fun pick(text: String): GoatBotSuggestionRow? = GoatBotTriggerEngine.buildSections(
        GoatBotTriggerEngine.detect(text, text.length), GoatBotTriggerSources(bots = bots, currentBotId = "shuffle"), canOpenModel = false, canClear = false,
    ).flatMap { it.rows }.firstOrNull { it.id == "bot:main" }

    @Test
    fun theListStillOffersTheBotWhenAnEndingIsTyped() {
        assertEquals("bot:main", pick("@GOAT에게")?.id)
        assertEquals("bot:main", pick("@goa")?.id)
        assertNull(pick("@GOAT에게서"))
    }

    @Test
    fun aPickAtTheStartIsTheRecipientAndAnywhereElseAReference() {
        val first = pick("@GOAT")!!
        assertEquals(GoatBotComposerTarget("main", "GOAT"), first.botTarget)
        assertNull(first.insertText)

        val later = pick("Ask @GOAT")!!
        assertNull("In the middle of a message a bot is only named", later.botTarget)
        assertEquals("[GOAT](goat-thread://v1/thr_goat)", later.insertText)
        assertEquals("main", later.threadRecord?.botId)
        val sent = buildBotSendContextRecords(null, "Ask ${later.insertText}", listOf(later.threadRecord!!))
        assertEquals("thread", sent.getJSONObject(0).getString("kind"))
        assertEquals("thr_goat", sent.getJSONObject(0).getString("threadId"))
        assertEquals("main", sent.getJSONObject(0).getString("botId"))
        assertEquals("GOAT", sent.getJSONObject(0).getString("botName"))
    }

    @Test
    fun aThreadMessageThatNamesABotCarriesTheBot() {
        val record = ComposerContextWireRecord.Thread("thr_thr_goat", "thr_goat", "GOAT", botId = "main", botName = "GOAT")
        val text = "Ask [Bot: GOAT](thread:thr_goat) about it"
        val sent = ComposerContextWireCodec.toJsonArray(ComposerContextWireCodec.collectReferencedContextRecords(text, listOf(record)))
        assertEquals(1, sent.length())
        assertEquals("thread", sent.getJSONObject(0).getString("kind"))
        assertEquals("main", sent.getJSONObject(0).getString("botId"))
        assertEquals("GOAT", sent.getJSONObject(0).getString("botName"))
        val plain = ComposerContextWireCodec.toJsonArray(ComposerContextWireCodec.collectReferencedContextRecords("[Thread: Lane](thread:thr_a)"))
        assertTrue(plain.getJSONObject(0).isNull("botId"))
    }
}
