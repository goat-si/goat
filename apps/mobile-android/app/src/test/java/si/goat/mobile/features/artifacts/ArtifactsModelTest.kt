package si.goat.mobile.features.artifacts

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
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
