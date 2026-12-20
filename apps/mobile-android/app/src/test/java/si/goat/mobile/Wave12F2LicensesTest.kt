package si.goat.mobile

import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.settings.about.AssetLicenseManifestSource
import si.goat.mobile.features.settings.about.SettingsLicenseCatalog
import si.goat.mobile.features.settings.about.SettingsLicenseEntry
import si.goat.mobile.features.settings.about.SettingsLicenseManifestSource
import si.goat.mobile.features.settings.about.SettingsLicensesLoadState
import si.goat.mobile.features.settings.about.SettingsLicensesUiState
import si.goat.mobile.features.settings.about.SettingsLicensesViewModel
import si.goat.mobile.features.settings.about.decodeLicenseManifest
import java.io.File

/** N5-307 tests: bundled Android license manifest decoding, flat catalog, ViewModel, and committed asset. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Wave12F2LicensesTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(dispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun decodesInlineAndDeduplicatedManifestPreservingOrderAndKeys() {
        val json = """
            {
              "schemaVersion": 1,
              "texts": {
                "apache-2-0": "Apache License\nVersion 2.0, January 2004"
              },
              "entries": [
                {
                  "kind": "package",
                  "name": "zeta:second-sorted-but-first-in-manifest",
                  "version": "2.1.0",
                  "license": "Apache-2.0",
                  "bundles": ["android"],
                  "noticeTextId": "apache-2-0",
                  "sourceUrl": "https://example.com/zeta"
                },
                {
                  "kind": "custom",
                  "name": "alpha-notice",
                  "version": null,
                  "license": "MIT",
                  "bundles": ["android", "device-tools"],
                  "noticeText": "MIT License text",
                  "sourceUrl": null
                }
              ]
            }
        """.trimIndent()

        val entries = decodeLicenseManifest(json)
        assertNotNull(entries)
        entries!!
        assertEquals(2, entries.size)
        assertEquals(
            listOf("zeta:second-sorted-but-first-in-manifest", "alpha-notice"),
            entries.map { it.name },
        )
        assertEquals(
            SettingsLicenseCatalog.entryKey("package", "zeta:second-sorted-but-first-in-manifest", "2.1.0"),
            entries[0].entryKey,
        )
        assertEquals("Apache License\nVersion 2.0, January 2004", entries[0].noticeText)
        assertEquals("https://example.com/zeta", entries[0].safeSourceUrl)

        assertEquals(
            SettingsLicenseCatalog.entryKey("custom", "alpha-notice", null),
            entries[1].entryKey,
        )
        assertEquals("MIT License text", entries[1].noticeText)
        assertNull(entries[1].version)
        assertNull(entries[1].sourceUrl)
        assertEquals(listOf("android", "device-tools"), entries[1].bundles)
    }

    @Test
    fun rejectsBadSchemaDuplicateKeyAndMalformedEntries() {
        assertNull(decodeLicenseManifest("not-json"))
        assertNull(
            decodeLicenseManifest("""{"schemaVersion": 2, "entries": []}"""),
        )
        assertNull(
            decodeLicenseManifest("""{"schemaVersion": "1", "entries": []}"""),
        )
        // Duplicate entry key
        assertNull(
            decodeLicenseManifest(
                """
                {
                  "schemaVersion": 1,
                  "entries": [
                    {"kind": "package", "name": "a:b", "version": "1.0", "license": "MIT", "bundles": ["android"], "noticeText": "one", "sourceUrl": null},
                    {"kind": "package", "name": "a:b", "version": "1.0", "license": "MIT", "bundles": ["android"], "noticeText": "two", "sourceUrl": null}
                  ]
                }
                """.trimIndent(),
            ),
        )
        // Unsupported kind
        assertNull(
            decodeLicenseManifest(
                """
                {
                  "schemaVersion": 1,
                  "entries": [
                    {"kind": "library", "name": "a:b", "version": "1.0", "license": "MIT", "bundles": ["android"], "noticeText": "x", "sourceUrl": null}
                  ]
                }
                """.trimIndent(),
            ),
        )
        // Empty bundles
        assertNull(
            decodeLicenseManifest(
                """
                {
                  "schemaVersion": 1,
                  "entries": [
                    {"kind": "package", "name": "a:b", "version": "1.0", "license": "MIT", "bundles": [], "noticeText": "x", "sourceUrl": null}
                  ]
                }
                """.trimIndent(),
            ),
        )
        // Non-HTTP sourceUrl
        assertNull(
            decodeLicenseManifest(
                """
                {
                  "schemaVersion": 1,
                  "entries": [
                    {"kind": "package", "name": "a:b", "version": "1.0", "license": "MIT", "bundles": ["android"], "noticeText": "x", "sourceUrl": "javascript:alert(1)"}
                  ]
                }
                """.trimIndent(),
            ),
        )
        // Dangling noticeTextId
        assertNull(
            decodeLicenseManifest(
                """
                {
                  "schemaVersion": 1,
                  "texts": {},
                  "entries": [
                    {"kind": "package", "name": "a:b", "version": "1.0", "license": "MIT", "bundles": ["android"], "noticeTextId": "missing", "sourceUrl": null}
                  ]
                }
                """.trimIndent(),
            ),
        )
        // Non-string version
        assertNull(
            decodeLicenseManifest(
                """
                {
                  "schemaVersion": 1,
                  "entries": [
                    {"kind": "package", "name": "a:b", "version": 123, "license": "MIT", "bundles": ["android"], "noticeText": "x", "sourceUrl": null}
                  ]
                }
                """.trimIndent(),
            ),
        )
        // Blank notice text
        assertNull(
            decodeLicenseManifest(
                """
                {
                  "schemaVersion": 1,
                  "entries": [
                    {"kind": "package", "name": "a:b", "version": "1.0", "license": "MIT", "bundles": ["android"], "noticeText": "   ", "sourceUrl": null}
                  ]
                }
                """.trimIndent(),
            ),
        )
    }

    @Test
    fun viewModelReachesUnavailableForNullSourceAndLoadedForRealListWithFlatSearch() = runTest(dispatcher) {
        val unavailableVm = SettingsLicensesViewModel(SettingsLicenseManifestSource { null })
        unavailableVm.load()
        advanceUntilIdle()
        assertEquals(SettingsLicensesLoadState.Unavailable, unavailableVm.uiState.value.loadState)

        val entries = listOf(
            SettingsLicenseEntry(
                entryKey = SettingsLicenseCatalog.entryKey("package", "androidx.compose.runtime:runtime", "1.7.6"),
                name = "androidx.compose.runtime:runtime",
                version = "1.7.6",
                license = "Apache-2.0",
                bundles = listOf("android"),
                noticeText = "Apache License Version 2.0",
                sourceUrl = "https://cs.android.com/androidx/platform/frameworks/support",
            ),
            SettingsLicenseEntry(
                entryKey = SettingsLicenseCatalog.entryKey("package", "net.java.dev.jna:jna", "5.17.0"),
                name = "net.java.dev.jna:jna",
                version = "5.17.0",
                license = "Apache-2.0 OR LGPL-2.1-or-later",
                bundles = listOf("android"),
                noticeText = "Java Native Access notice",
                sourceUrl = "https://github.com/java-native-access/jna",
            ),
        )
        val loadedVm = SettingsLicensesViewModel(SettingsLicenseManifestSource { entries })
        loadedVm.load()
        advanceUntilIdle()
        assertEquals(SettingsLicensesLoadState.Loaded(entries), loadedVm.uiState.value.loadState)
        assertEquals(entries, loadedVm.uiState.value.filteredEntries)

        loadedVm.setQuery("jna lgpl")
        assertEquals(listOf("net.java.dev.jna:jna"), loadedVm.uiState.value.filteredEntries.map { it.name })

        loadedVm.setQuery("1.7.6 android")
        assertEquals(
            listOf("androidx.compose.runtime:runtime"),
            loadedVm.uiState.value.filteredEntries.map { it.name },
        )

        loadedVm.setQuery("no-match-anywhere")
        assertTrue(loadedVm.uiState.value.filteredEntries.isEmpty())
    }

    @Test
    fun catalogAndUiStateExposeNoGroupingApi() {
        assertTrue(
            "SettingsLicenseCatalog must not expose groupEntries",
            SettingsLicenseCatalog::class.java.declaredMethods.none { it.name == "groupEntries" },
        )
        assertTrue(
            "SettingsLicensesUiState must not expose groupedEntries",
            SettingsLicensesUiState::class.java.declaredMethods.none { it.name == "getGroupedEntries" },
        )
    }

    @Test
    fun committedAndroidAssetDecodesWithRealProductionDependencies() {
        val assetFile = File("src/main/assets/third_party_licenses.json")
        assertTrue("Expected bundled asset at ${assetFile.absolutePath}", assetFile.isFile)
        val entries = decodeLicenseManifest(assetFile.readText(Charsets.UTF_8))
        assertNotNull("Bundled third_party_licenses.json must decode cleanly", entries)
        entries!!
        assertTrue("Expected more than 20 entries, got ${entries.size}", entries.size > 20)
        assertEquals("Entry keys must be unique", entries.size, entries.map { it.entryKey }.toSet().size)
        assertTrue(
            "Every entry must have non-blank notice text",
            entries.all { it.noticeText.isNotBlank() },
        )
        assertTrue(
            "Every entry must declare android bundle",
            entries.all { it.bundles == listOf("android") },
        )
        val names = entries.map { it.name }.toSet()
        assertTrue("Expected androidx.compose.runtime:runtime in manifest", "androidx.compose.runtime:runtime" in names)
        assertTrue("Expected org.jetbrains.kotlin:kotlin-stdlib in manifest", "org.jetbrains.kotlin:kotlin-stdlib" in names)

        val context = ApplicationProvider.getApplicationContext<android.content.Context>()
        val loadedFromAssets = AssetLicenseManifestSource(context).load()
        assertEquals(entries, loadedFromAssets)
        assertNull(AssetLicenseManifestSource(context, "does_not_exist.json").load())
    }
}
