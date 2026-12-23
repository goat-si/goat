package si.goat.mobile.features.secrets

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.inbox.InboxSecretKind

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PendingComposerSecretsStoreTest {
    private var now = 1_000L
    private val timers = mutableListOf<Pair<Long, () -> Unit>>()
    private val store = PendingComposerSecretsStore({ now }) { delay, action -> timers += now + delay to action }
    private val key = "s" + "k-" + "Zx9".repeat(8)
    private val other = "gh" + "p_" + "Zx9".repeat(12)
    private val request = SecretRequestKey("env::thr", "req")

    private fun runTimers() {
        val due = timers.filter { it.first <= now }
        timers.removeAll(due)
        due.forEach { it.second() }
    }

    private fun draftWith(value: String, requestKey: SecretRequestKey = request) =
        store.draft(requestKey, InboxSecretKind.SECRET).also { it.fill(SecretRequestDraft.FIELD_SECRET, value) }

    private fun SecretRequestDraft.secret() = field(SecretRequestDraft.FIELD_SECRET).text.toString()

    @Test
    fun aShortTripToAPasswordManagerKeepsTheDraft() {
        val draft = draftWith("typed")
        val card = store.openRequest(draft) { true }
        store.onAppVisible(false)
        now += SECRET_RETENTION_MS - 1
        runTimers()
        store.onAppVisible(true)
        assertEquals("typed", draft.secret())
        // Back in the app, the old deadline is gone.
        now += 1
        runTimers()
        assertEquals("typed", draft.secret())
        card.close()
    }

    @Test
    fun twoMinutesAwayClearsEverything() {
        val draft = draftWith("typed")
        store.openRequest(draft) { true }
        store.holdThread("env::thr")
        val chip = store.add("env::thr", "API_KEY", key)!!
        store.onAppVisible(false)
        now += SECRET_RETENTION_MS + TIMER_MARGIN_MS
        runTimers()
        assertFalse(draft.hasValue)
        assertNull(store.value("env::thr", chip.id))
        assertTrue(store.chips("env::thr").value.isEmpty())
    }

    @Test
    fun aLateTimerDoesNotKeepAValueReadable() {
        store.holdThread("env::thr").close()
        val chip = store.add("env::thr", "API_KEY", key)!!
        now += SECRET_RETENTION_MS
        assertNull(store.value("env::thr", chip.id))
        assertFalse(draftAfterReturn().hasValue)
    }

    private fun draftAfterReturn(): SecretRequestDraft {
        val draft = draftWith("typed")
        store.openRequest(draft) { true }.close()
        now += SECRET_RETENTION_MS
        val again = store.draft(request, InboxSecretKind.SECRET)
        assertNotSame(draft, again)
        assertFalse(draft.hasValue)
        return again
    }

    @Test
    fun theDraftSurvivesThePagerAndASecondWindow() {
        val draft = draftWith("typed")
        val first = store.openRequest(draft) { true }
        val second = store.openRequest(draft) { true }
        first.close()
        first.close()
        now += SECRET_RETENTION_MS * 2
        runTimers()
        assertEquals("typed", draft.secret())
        second.close()
        now += 1_000
        assertSame(draft, store.draft(request, InboxSecretKind.SECRET))
        assertEquals("typed", draft.secret())
    }

    @Test
    fun aPastedKeyFillsTheOpenRequestAndIsNotSent() {
        val draft = store.draft(request, InboxSecretKind.SECRET)
        val card = store.openRequest(draft) { true }
        assertEquals(ComposerPasteRoute.FilledRequest("req", ""), store.routePaste("env::thr", "  $key\n"))
        assertEquals(key, draft.secret())
        assertEquals(SecretSubmission.IDLE, draft.submission)
        assertTrue(store.chips("env::thr").value.isEmpty())
        // A second key never replaces what is already there.
        assertTrue(store.routePaste("env::thr", other) is ComposerPasteRoute.HeldAsChips)
        assertEquals(key, draft.secret())
        card.close()
    }

    @Test
    fun aPasteNeverReachesARequestItDoesNotFit() {
        val login = store.draft(SecretRequestKey("env::thr", "login"), InboxSecretKind.LOGIN)
        store.openRequest(login) { true }
        val elsewhere = store.draft(SecretRequestKey("env::other", "x"), InboxSecretKind.SECRET)
        store.openRequest(elsewhere) { true }
        val locked = store.draft(SecretRequestKey("env::thr", "locked"), InboxSecretKind.SECRET)
        store.openRequest(locked) { false }
        val closed = store.draft(SecretRequestKey("env::thr", "closed"), InboxSecretKind.SECRET)
        store.openRequest(closed) { true }.close()
        val route = store.routePaste("env::thr", key)
        assertEquals(ComposerPasteRoute.HeldAsChips("", listOf("OPENAI_API_KEY")), route)
        assertFalse(listOf(login, elsewhere, locked, closed).any { it.hasValue })
        val open = store.draft(request, InboxSecretKind.SECRET)
        store.openRequest(open) { true }
        assertTrue(store.routePaste("env::thr", "$key\n$other") is ComposerPasteRoute.HeldAsChips)
        assertFalse(open.hasValue)
    }

    @Test
    fun chipsLeaveNothingOfTheKeyInTheMessage() {
        val route = store.routePaste("env::thr", "First line\nexport OPENAI_KEY=\"$key\"\nuse $other please\nlast") as ComposerPasteRoute.HeldAsChips
        assertEquals("First line\nuse please\nlast", route.remainingText)
        assertEquals(listOf("OPENAI_KEY", "GITHUB_TOKEN"), route.names)
        val chips = store.chips("env::thr").value
        assertTrue(chips.none { it.secured })
        assertFalse(chips.toString().contains(key) || chips.toString().contains(other))
        store.secureAll("env::thr")
        assertTrue(store.chips("env::thr").value.all { it.secured })
        // The same key again is the same chip.
        assertEquals(listOf("GITHUB_TOKEN"), (store.routePaste("env::thr", other) as ComposerPasteRoute.HeldAsChips).names)
        assertEquals(2, store.chips("env::thr").value.size)
        assertEquals(ComposerPasteRoute.PlainText, store.routePaste("env::thr", "just words"))
    }

    @Test
    fun namesStayUniqueAndNeverContainTheKey() {
        val first = store.add("env::thr", "API_KEY", key)!!
        assertNull(store.add("env::thr", "API_KEY", other))
        assertEquals(first.id, store.add("env::thr", "API_KEY", other, replace = true)!!.id)
        assertEquals(other, store.value("env::thr", first.id))
        assertNull(store.add("env::thr", "MY_$other", "something-else"))
        val second = store.add("env::thr", "SECOND", key)!!
        assertEquals(SecretNameProblem.TAKEN, store.rename("env::thr", second.id, "API_KEY"))
        assertEquals(SecretNameProblem.INVALID, store.rename("env::thr", second.id, "has space"))
        assertNull(store.rename("env::thr", second.id, "API_KEY", replace = true))
        assertEquals(listOf(second.id), store.chips("env::thr").value.map { it.id })
        assertEquals(key, store.value("env::thr", second.id))
    }

    @Test
    fun nothingPrintsAValue() {
        val draft = draftWith(key)
        store.add("env::thr", "API_KEY", key)
        val save = draft.vaultSaveFor("API_KEY", key, null)
        val detected = ComposerSecretScanner.detect(key)
        for (printed in listOf(store.toString(), draft.toString(), save.toString(), detected.toString(), store.chips("env::thr").value.toString())) {
            assertFalse(printed, printed.contains(key))
        }
    }

    @Test
    fun droppedValuesAreOverwritten() {
        val draft = draftWith(key)
        val save = draft.vaultSaveFor("API_KEY", key, null)
        assertSame(save, draft.vaultSaveFor("API_KEY", key, null))
        val next = draft.vaultSaveFor("API_KEY", other, null)
        assertNotSame(save.clientRequestId, next.clientRequestId)
        assertTrue(save.value.all { it == '\u0000' })
        store.clearDraft(request)
        assertTrue(next.value.all { it == '\u0000' })
        assertNotNull(draft)
    }

    @Test
    fun threadKeysMatchInEitherSpelling() {
        assertEquals(secretThreadKey("env", "thr"), secretThreadKey("env", "env::thr"))
        assertEquals(secretThreadKey("env", "thr"), secretThreadKey("", "env::thr"))
        assertFalse(secretThreadKey("env", "thr") == secretThreadKey("other", "thr"))
    }
}
