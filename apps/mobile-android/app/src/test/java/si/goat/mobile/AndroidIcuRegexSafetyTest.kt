package si.goat.mobile

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.voiceinput.VoiceDraftSnapshot
import si.goat.mobile.features.voiceinput.VoiceTranscriptCommit
import si.goat.mobile.features.voiceinput.resolveVoiceTranscriptCommit

/** Guards Android ART startup against JVM-only java.util.regex inline flags. */
class AndroidIcuRegexSafetyTest {
    private fun androidMainDir(): File = listOf(
        File("src/main"),
        File("app/src/main"),
        File("apps/mobile-android/app/src/main"),
    ).firstOrNull { it.isDirectory } ?: error("Android src/main not found")

    @Test
    fun mainSourcesContainNoUnicodeCharacterClassInlineFlag() {
        val offenders = androidMainDir().walkTopDown()
            .filter { it.isFile && it.extension in setOf("kt", "java") }
            .filter { "(?U)" in it.readText() }
            .map { it.relativeTo(androidMainDir()).path }
            .toList()
        assertTrue("Android ICU rejects (?U) in: $offenders", offenders.isEmpty())
    }

    @Test
    fun voiceWhitespaceEdgesUseAndroidSafeCharacterClassification() {
        val captured = VoiceDraftSnapshot("composer", "hello", 5, 5, 1)
        val current = captured
        val result = resolveVoiceTranscriptCommit(captured, current, "world", "en-US")
        assertEquals(VoiceTranscriptCommit.Committed("hello world", 11), result)

        val unicodeSpace = VoiceDraftSnapshot("composer", "hello\u2003world", 5, 5, 1)
        val unicodeResult = resolveVoiceTranscriptCommit(unicodeSpace, unicodeSpace, "there", "en-US")
        assertTrue(unicodeResult is VoiceTranscriptCommit.Committed)
        assertEquals("hello there\u2003world", (unicodeResult as VoiceTranscriptCommit.Committed).text)
    }
}
