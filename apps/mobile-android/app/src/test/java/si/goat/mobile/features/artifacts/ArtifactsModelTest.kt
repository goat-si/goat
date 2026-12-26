package si.goat.mobile.features.artifacts

import android.content.Context
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.BarChart
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.Language
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteParams

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ArtifactsModelTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    private val strings: ArtifactStrings by lazy {
        ResourcesArtifactStrings(ApplicationProvider.getApplicationContext<Context>().resources)
    }

    private fun record(
        id: String,
        title: String,
        updatedAtMs: Long,
        kind: String = "markdown",
        pinnedCount: Int? = null,
        latestVersion: Int = 1,
    ) = ArtifactRecord(
        artifactId = id,
        title = title,
        kind = kind,
        latestVersion = latestVersion,
        latestVersionId = "artv_$id",
        updatedAtMs = updatedAtMs,
        createdAtMs = 1L,
        pinnedCount = pinnedCount,
    )

    private fun version(
        n: Int,
        pinned: Boolean = false,
        change: String = if (n == 1) "create" else "patch",
    ) = ArtifactVersionRecord(
        artifactId = "art_a",
        version = n,
        versionId = "artv_$n",
        contentSha256 = "sha$n",
        rawBytes = 10L,
        pinned = pinned,
        change = change,
        createdAtMs = n.toLong(),
    )

    @Test
    fun groupArtifacts_putsPinnedFirstAndRestNewestFirstFilteredByTitle() {
        val list = listOf(
            record("a", "Alpha plan", 1L),
            record("b", "Beta chart", 3L),
            record("c", "Gamma", 2L),
        )
        val groups = groupArtifacts(list, setOf("c"), "")
        assertEquals(listOf("c"), groups.pinned.map { it.artifactId })
        assertEquals(listOf("b", "a"), groups.recent.map { it.artifactId })

        val filtered = groupArtifacts(list, setOf("c"), "  PLAN ")
        assertEquals(emptyList<ArtifactRecord>(), filtered.pinned)
        assertEquals(listOf("a"), filtered.recent.map { it.artifactId })
    }

    @Test
    fun groupArtifacts_combinesKindFilterAndServerPinCountsAndTieBreaksByTitle() {
        val list = listOf(
            record("a", "Alpha plan", 1L, kind = "markdown"),
            record("b", "Alpha chart", 3L, kind = "chart_json", pinnedCount = 1),
            record("d", "Zeta", 5L, kind = "code", pinnedCount = 0),
            record("e", "Beta", 5L, kind = "code", pinnedCount = 0),
        )
        val chartGroups = groupArtifacts(list, emptySet(), "alpha", "chart_json")
        assertEquals(listOf("b"), chartGroups.pinned.map { it.artifactId })
        assertEquals(emptyList<ArtifactRecord>(), chartGroups.recent)

        // When server explicitly says pinnedCount == 0, local pinnedIds does not override it.
        val codeGroups = groupArtifacts(list, setOf("d"), "", "code")
        assertEquals(emptyList<ArtifactRecord>(), codeGroups.pinned)
        assertEquals(listOf("e", "d"), codeGroups.recent.map { it.artifactId })
    }

    @Test
    fun hasPinnedVersion_checksAnyPinnedVersionInDetail() {
        val unpinned = ArtifactDetail(record("a", "A", 1L), listOf(version(1, false), version(2, false)))
        val pinned = ArtifactDetail(record("a", "A", 1L), listOf(version(1, false), version(2, true)))
        assertFalse(hasPinnedVersion(unpinned))
        assertTrue(hasPinnedVersion(pinned))
    }

    @Test
    fun selectVersion_picksWantedIfPresentElseNewest() {
        val versions = listOf(version(3), version(2), version(1))
        assertEquals(2, selectVersion(versions, 2)?.version)
        assertEquals(3, selectVersion(versions, 9)?.version)
        assertEquals(3, selectVersion(versions, null)?.version)
        assertNull(selectVersion(emptyList(), null))
    }

    @Test
    fun pinToggle_enforcesMaxPinnedVersionsAndOfflineRule() {
        val some = listOf(version(2), version(1, pinned = true))
        assertEquals(PinToggle(PinAction.PIN, disabled = false), pinToggle(some, 2, connected = true))
        assertEquals(PinToggle(PinAction.UNPIN, disabled = false), pinToggle(some, 1, connected = true))

        val full = List(ARTIFACT_MAX_PINNED_VERSIONS + 1) { index ->
            version(index + 1, pinned = index < ARTIFACT_MAX_PINNED_VERSIONS)
        }
        assertEquals(
            PinToggle(PinAction.PIN, disabled = true, reason = PinDisableReason.LIMIT),
            pinToggle(full, ARTIFACT_MAX_PINNED_VERSIONS + 1, connected = true),
        )
        assertEquals(
            PinToggle(PinAction.UNPIN, disabled = false),
            pinToggle(full, 1, connected = true),
        )

        assertEquals(
            PinToggle(PinAction.UNPIN, disabled = true, reason = PinDisableReason.OFFLINE),
            pinToggle(listOf(version(1, pinned = true)), 1, connected = false),
        )
        assertEquals(
            PinToggle(PinAction.PIN, disabled = true, reason = PinDisableReason.OFFLINE),
            pinToggle(listOf(version(1, pinned = false)), 1, connected = false),
        )
        assertEquals(25, ARTIFACT_MAX_PINNED_VERSIONS)
    }

    @Test
    fun artifactSource_neverCallsCachedTextLive() {
        assertEquals(ArtifactSource.Live, artifactSource(connected = true, liveLoaded = true, cachedSavedAtMs = null))
        assertEquals(
            ArtifactSource.Cached(5L),
            artifactSource(connected = true, liveLoaded = false, cachedSavedAtMs = 5L),
        )
        assertEquals(
            ArtifactSource.Cached(5L),
            artifactSource(connected = false, liveLoaded = true, cachedSavedAtMs = 5L),
        )
        assertEquals(
            ArtifactSource.Unavailable,
            artifactSource(connected = false, liveLoaded = false, cachedSavedAtMs = null),
        )
    }

    @Test
    fun viewerFor_and_sandboxDocument_matchRnRules() {
        assertEquals(ArtifactViewerKind.SANDBOXED_HTML, viewerFor("html"))
        assertEquals(ArtifactViewerKind.SANDBOXED_HTML, viewerFor("svg"))
        assertEquals(ArtifactViewerKind.CHART, viewerFor("chart_json"))
        assertEquals(ArtifactViewerKind.MARKDOWN, viewerFor("markdown"))
        assertEquals(ArtifactViewerKind.MERMAID, viewerFor("mermaid"))
        assertEquals(ArtifactViewerKind.SOURCE, viewerFor("code"))
        assertEquals(ArtifactViewerKind.SOURCE, viewerFor("react"))

        val svgDoc = sandboxDocument("svg", "<svg/>")
        assertEquals(
            "<!doctype html><html><body style=\"margin:0;display:flex;justify-content:center\"><svg/></body></html>",
            svgDoc,
        )
        assertEquals("<p>x</p>", sandboxDocument("html", "<p>x</p>"))
    }

    @Test
    fun artifactIcon_mapsEveryKindToDistinctMaterialIcon() {
        assertEquals(Icons.Rounded.Language, artifactIcon("html"))
        assertEquals(Icons.Rounded.Description, artifactIcon("markdown"))
        assertEquals(Icons.Rounded.Image, artifactIcon("svg"))
        assertEquals(Icons.Rounded.AccountTree, artifactIcon("mermaid"))
        assertEquals(Icons.Rounded.BarChart, artifactIcon("chart_json"))
        assertEquals(Icons.Rounded.Code, artifactIcon("code"))
        assertEquals(Icons.Rounded.Code, artifactIcon("unknown"))
    }

    @Test
    fun artifactLanguage_and_lineNumbers_and_kindLabel() {
        assertEquals("tsx", artifactLanguage("code", "screen.TSX"))
        assertEquals("kt", artifactLanguage("code", "Main.kt"))
        assertEquals("code", artifactLanguage("code", "screen.unknown"))
        assertEquals("markdown", artifactLanguage("markdown", "screen.ts"))

        assertEquals("1", artifactLineNumbers(""))
        assertEquals("1\n2\n3\n4", artifactLineNumbers("first\n\nlast\n"))

        assertEquals("HTML", kindLabel("html", strings))
        assertEquals("Markdown", kindLabel("markdown", strings))
        assertEquals("SVG", kindLabel("svg", strings))
        assertEquals("Mermaid", kindLabel("mermaid", strings))
        assertEquals("Chart", kindLabel("chart_json", strings))
        assertEquals("Code", kindLabel("code", strings))
        assertEquals("custom", kindLabel("custom", strings))
    }

    @Test
    fun validateArtifactTitle_checksLengthAndControlChars() {
        assertNull(validateArtifactTitle(""))
        assertNull(validateArtifactTitle("   "))
        assertEquals("Valid title", validateArtifactTitle("  Valid title  "))
        assertEquals("a".repeat(200), validateArtifactTitle("a".repeat(200)))
        assertNull(validateArtifactTitle("a".repeat(201)))
        // 200 surrogate-pair emoji count as 200 Unicode code points (valid).
        val emoji200 = "\uD83D\uDE80".repeat(200)
        assertEquals(emoji200, validateArtifactTitle(emoji200))
        assertNull(validateArtifactTitle(emoji200 + "\uD83D\uDE80"))
        assertNull(validateArtifactTitle("bad\ntitle"))
        assertNull(validateArtifactTitle("bad\u0000title"))
        assertNull(validateArtifactTitle("bad\u007Ftitle"))
        assertNull(validateArtifactTitle("bad\u009Ftitle"))
    }

    @Test
    fun saveFileExtensions_mimeTypes_andExportFileName() {
        assertEquals("html", artifactFileExtension("html"))
        assertEquals("md", artifactFileExtension("markdown"))
        assertEquals("svg", artifactFileExtension("svg"))
        assertEquals("mmd", artifactFileExtension("mermaid"))
        assertEquals("json", artifactFileExtension("chart_json"))
        assertEquals("txt", artifactFileExtension("code"))
        assertEquals("txt", artifactFileExtension("other"))

        assertEquals("text/html", artifactMimeType("html"))
        assertEquals("text/markdown", artifactMimeType("markdown"))
        assertEquals("image/svg+xml", artifactMimeType("svg"))
        assertEquals("application/json", artifactMimeType("chart_json"))
        assertEquals("text/plain", artifactMimeType("mermaid"))

        assertEquals(
            "Release_report.md",
            artifactExportFileName(record("a", "Release / report", 1L, kind = "markdown")),
        )
        assertEquals(
            "artifact.txt",
            artifactExportFileName(record("a", "   ", 1L, kind = "code")),
        )
    }

    @Test
    @Config(sdk = [34], qualifiers = "ko")
    fun aVersionSaysHowItWasMadeInKorean() = assertEquals(listOf("생성", "수정", "교체", "복원", "someday"), changeWords())

    /** The words of iOS (Localizable.xcstrings), in every language of the app. */
    @Test
    fun aVersionSaysHowItWasMadeInEveryLanguage() {
        val app = ApplicationProvider.getApplicationContext<Context>()
        val expected = mapOf(
            "en" to listOf("create", "patch", "replace", "restore"),
            "de" to listOf("erstellt", "bearbeitet", "ersetzt", "wiederhergestellt"),
            "es" to listOf("creada", "editada", "reemplazada", "restaurada"),
            "fr" to listOf("création", "modification", "remplacement", "restauration"),
            "ja" to listOf("作成", "編集", "置き換え", "復元"),
            "ko" to listOf("생성", "수정", "교체", "복원"),
            "pt-BR" to listOf("criada", "editada", "substituída", "restaurada"),
            "ru" to listOf("создание", "правка", "замена", "восстановление"),
            "zh" to listOf("创建", "编辑", "替换", "恢复"),
        )
        for ((language, words) in expected) {
            val config = android.content.res.Configuration(app.resources.configuration).apply { setLocale(java.util.Locale.forLanguageTag(language)) }
            assertEquals(language, words + "someday", changeWords(ResourcesArtifactStrings(app.createConfigurationContext(config).resources)))
        }
    }

    /** An unknown word stays as the host sent it. */
    private fun changeWords(strings: ArtifactStrings = this.strings) = listOf("create", "patch", "replace", "restore", "someday")
        .map { artifactVersionDetailLine(version(1, change = it), strings, "Dec 19").split(" · ")[1] }

    @Test
    fun versionAndNoticeStrings_matchRnCopyExactly() {
        val rec = record("a", "Design doc", 1L, kind = "markdown", latestVersion = 3)
        assertEquals("v3 · Markdown · Live", artifactRowSubtitle(rec, ArtifactSource.Live, strings))
        assertEquals("v3 · Markdown · Cached copy", artifactRowSubtitle(rec, ArtifactSource.Cached(10L), strings))
        assertEquals("v3 · Markdown · Not available offline", artifactRowSubtitle(rec, ArtifactSource.Unavailable, strings))

        assertEquals(
            "v3 of 3 · Latest · Mac Studio",
            artifactVersionSummaryLine(version = 3, versionCount = 3, latestVersion = 3, machineLabel = "Mac Studio", strings = strings),
        )
        assertEquals(
            "v2 of 3 · Mac Studio",
            artifactVersionSummaryLine(version = 2, versionCount = 3, latestVersion = 3, machineLabel = "Mac Studio", strings = strings),
        )
        assertEquals(
            "Version 2 · patch · Dec 19",
            artifactVersionDetailLine(version(2, change = "patch"), strings, "Dec 19"),
        )
        assertEquals("Delete Design doc and its 3 versions?", artifactDeleteConfirmMessage("Design doc", 3, strings))
        assertEquals(
            "This artifact already has 25 pinned versions. Unpin one first.",
            artifactPinLimitErrorMessage(strings),
        )
        assertEquals(
            "25 versions are pinned, the most an artifact keeps. Unpin one to pin this one.",
            artifactPinLimitNoteMessage(strings),
        )
        assertEquals(
            "Connect to Mac Studio to change pins.",
            artifactPinOfflineNoteMessage("Mac Studio", strings),
        )
    }

    @Test
    fun artifactViewerRoute_roundTripsAllParamsAndHandlesMissing() {
        val route = artifactViewerRoute(
            environmentId = "env-1",
            machineLabel = "Mac Studio",
            artifactId = "art-42",
            version = 3,
            showActions = true,
        )
        assertEquals("env-1", route.params["environmentId"])
        assertEquals("Mac Studio", route.params["machineLabel"])
        assertEquals("art-42", route.params["artifactId"])
        assertEquals("3", route.params["version"])
        assertEquals("true", route.params["showActions"])

        val parsed = parseArtifactViewerRoute(route)
        assertEquals(
            ArtifactViewerRouteArgs(
                environmentId = "env-1",
                machineLabel = "Mac Studio",
                artifactId = "art-42",
                version = 3,
                showActions = true,
            ),
            parsed,
        )

        val minimal = artifactViewerRoute("env-1", "Mac", "art-1")
        assertNull(minimal.params["version"])
        assertEquals(
            ArtifactViewerRouteArgs("env-1", "Mac", "art-1", version = null, showActions = false),
            parseArtifactViewerRoute(minimal),
        )

        assertNull(parseArtifactViewerRoute(GoatRoute.ArtifactViewer(GoatRouteParams.None)))
        assertNull(
            parseArtifactViewerRoute(
                GoatRoute.ArtifactViewer(GoatRouteParams(mapOf("environmentId" to "env-1"))),
            ),
        )
    }
}
