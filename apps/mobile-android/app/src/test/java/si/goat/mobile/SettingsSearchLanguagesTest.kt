package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsHub
import si.goat.mobile.features.settings.SettingsHubInputs
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSearch
import si.goat.mobile.features.settings.SettingsSurface
import si.goat.mobile.features.settings.settingsText

/** The Settings search finds a page by the name a person reads, in every language of the app. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class SettingsSearchLanguagesTest {
    private val hub = listOf(SettingsEnvironmentKind.V1, SettingsEnvironmentKind.GOAT2).flatMap { kind ->
        val computer = SettingsEnvironment(id = "mac", label = "Mac", kind = kind, memoryReachable = true, connected = true)
        SettingsHub.build(SettingsSurface.resolve(listOf(computer), SettingsScope()), SettingsHubInputs(selectedProjectLabel = "goat"))
    }

    private fun shown(name: String) = settingsText(RuntimeEnvironment.getApplication().resources, name)

    private fun found(query: String): Set<String> =
        SettingsSearch.filter(hub, query, nameOnScreen = ::shown).flatMap { it.rows }.map { it.id }.toSet()

    @Test
    fun everyPageIsFoundByItsShownNameAndByItsEnglishName() {
        val pages = hub.flatMap { it.rows }.distinctBy { it.id }
        assertTrue("${pages.map { it.id }}", pages.size > 20)
        for (language in listOf("en", "ko", "ja", "zh", "de", "es", "fr", "pt-rBR", "ru")) {
            RuntimeEnvironment.setQualifiers("+$language")
            val missed = pages.flatMap { page -> listOf(page.label, shown(page.label)).filter { page.id !in found(it) }.map { "${page.id}: $it" } }
            assertEquals(language, emptyList<String>(), missed)
        }
    }

    @Test
    fun koreanFindsPagesByShortFormerAndRelatedWords() {
        RuntimeEnvironment.setQualifiers("+ko")
        assertEquals(setOf("SettingsLanguage"), found("언어"))
        assertEquals(setOf("SettingsNotifications"), found("알림"))
        assertEquals(setOf("SettingsMicrophone"), found("마이크"))
        assertTrue("memory-mac" in found("메모리"))
        assertTrue("SettingsAppearance" in found("테마"))
        assertTrue("the former word for a computer: ${found("머신")}", "SettingsEnvironments" in found("머신"))
        assertEquals(emptySet<String>(), found("없는낱말"))
    }

    @Test
    fun omoFindsProviderAccounts() {
        assertTrue("SettingsProviderAccounts" in found("OmO"))
    }

    @Test
    fun wordsWithoutSpacesAreFoundInside() {
        RuntimeEnvironment.setQualifiers("+zh")
        val archive = shown("Archived threads")
        assertTrue(archive, "SettingsArchive" in found(archive.takeLast(2)))
    }
}
