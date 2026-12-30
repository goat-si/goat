package si.goat.mobile

import android.app.Application
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.features.threads.agents.CapsuleStopPolicy
import si.goat.mobile.features.threads.agents.localizedStopMessage

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "ko-rKR")
class L10nAuditKoreanScreensTest {

    /** Review round 1, P2: the reason the computer gave for one failed Stop is never rewritten. */
    @Test
    fun aFailedStopKeepsTheWordsOfTheComputer() {
        val resources = ApplicationProvider.getApplicationContext<Application>().resources
        val copy = CopyTranslator.table(resources, R.array.l10n_capsule_stop_source, R.array.l10n_capsule_stop_text)
        for (reason in listOf("this thread: access denied", "lint; this thread", "Error: x; y", "404 Not Found")) {
            assertEquals(reason, localizedStopMessage(copy, reason))
        }
        assertEquals("다시 시도하세요.", localizedStopMessage(copy, "Try again."))
        assertEquals(
            "3개 중 1개를 중지했어요. 중지하지 못함: test: boom; 이 스레드",
            localizedStopMessage(copy, CapsuleStopPolicy.stopFailureSummary(listOf(
                si.goat.mobile.features.threads.agents.StopOutcome("c1", "lint", success = true),
                si.goat.mobile.features.threads.agents.StopOutcome("c2", "test", false, "boom"),
                si.goat.mobile.features.threads.agents.StopOutcome("p", "this thread", false),
            ))!!),
        )
    }
}
