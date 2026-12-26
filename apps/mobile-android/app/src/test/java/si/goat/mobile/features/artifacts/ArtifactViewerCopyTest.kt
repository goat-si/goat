package si.goat.mobile.features.artifacts

import android.content.Context
import android.content.res.Configuration
import androidx.test.core.app.ApplicationProvider
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.navigation.GoatLinkMatcher
import si.goat.mobile.navigation.GoatRoute

/** P0-12: the artifact viewer names how a version was made in the person's language, and never shows a machine id as its name. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ArtifactViewerCopyTest {
    private val wireWords = listOf("create", "patch", "replace", "restore", "update", "rename", "merge")

    private fun strings(tag: String): ArtifactStrings {
        val base = ApplicationProvider.getApplicationContext<Context>()
        val config = Configuration(base.resources.configuration).apply { setLocale(Locale.forLanguageTag(tag)) }
        return ResourcesArtifactStrings(base.createConfigurationContext(config).resources)
    }

    private fun version(change: String) = ArtifactVersionRecord(
        artifactId = "art_a",
        version = 2,
        versionId = "artv_2",
        contentSha256 = "sha",
        rawBytes = 10L,
        pinned = false,
        change = change,
        createdAtMs = 1L,
    )

    private fun changeWord(tag: String, change: String): String =
        artifactVersionDetailLine(version(change), strings(tag), "Dec 19").split(" · ")[1]

    @Test
    fun englishAndKoreanNameEveryChange() {
        assertEquals(
            listOf("Created", "Edited", "Replaced", "Restored", "Updated", "Renamed", "Changed"),
            wireWords.map { changeWord("en", it) },
        )
        assertEquals(
            listOf("생성", "수정", "교체", "복원", "업데이트", "이름 변경", "변경"),
            wireWords.map { changeWord("ko", it) },
        )
        assertEquals("Version 2 · Edited · Dec 19", artifactVersionDetailLine(version("patch"), strings("en"), "Dec 19"))
        assertEquals("버전 2 · 수정 · Dec 19", artifactVersionDetailLine(version("patch"), strings("ko"), "Dec 19"))
    }

    @Test
    fun noLocaleShowsTheWireWord() {
        for (tag in listOf("en", "de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh")) {
            for (word in wireWords) {
                val shown = changeWord(tag, word)
                assertNotEquals("$tag shows the raw word for $word", word, shown)
                assertFalse("$tag shows nothing for $word", shown.isBlank())
            }
        }
    }

    @Test
    fun aLinkWithoutAMachineNameCarriesNoMachineIdAsItsName() {
        val match = GoatLinkMatcher.match(listOf("artifacts", "3c8c75d1-921f-40c9-9642-4a7c436875bf", "art_9"))
        assertNotNull(match)
        val route = GoatLinkMatcher.route(match!!, emptyMap()) as GoatRoute.ArtifactViewer
        val args = parseArtifactViewerRoute(route)!!
        assertEquals("3c8c75d1-921f-40c9-9642-4a7c436875bf", args.environmentId)
        assertNotEquals(args.environmentId, args.machineLabel)

        val named = GoatLinkMatcher.route(match, mapOf("machineLabel" to "Mac Studio")) as GoatRoute.ArtifactViewer
        assertEquals("Mac Studio", parseArtifactViewerRoute(named)!!.machineLabel)
    }
}
