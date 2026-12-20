package si.goat.mobile.preview

import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactVersionRecord

/** Demo artifacts for [PreviewRichContentHost]: one of each RN kind, with versions and pins. */
internal object PreviewArtifactFixtures {
    const val MAX_PINNED = 25
    const val DEMO_THREAD_ID = "thread-m3b"
    const val DEMO_REPLY_ID = "msg-6"

    private const val DAY_MS = 86_400_000L
    private const val NOW = PreviewRichContentHost.DEMO_NOW_MS

    val ATTACHMENT_TEXT = """
        # Build notes

        - Preview flavor: assembled and unit tested.
        - 16 KB page alignment: verified on libgoat2_client.
    """.trimIndent()

    private data class Demo(
        val id: String,
        val title: String,
        val kind: String,
        val versions: List<String>,
        val pinned: Set<Int> = emptySet(),
        val starred: Boolean = false,
        val ageDays: Long,
    )

    private val demos = listOf(
        Demo(
            id = "art_demoreport",
            title = "Release readiness report",
            kind = "markdown",
            versions = listOf(REPORT_V1, REPORT_V2, REPORT_V3),
            pinned = setOf(2),
            starred = true,
            ageDays = 0,
        ),
        Demo("art_demodash", "Latency dashboard", "html", listOf(DASHBOARD_HTML), ageDays = 1),
        Demo("art_demoflow", "Pairing flow", "mermaid", listOf(FLOW_MERMAID), ageDays = 2),
        Demo("art_demochart", "Weekly token use", "chart_json", listOf(CHART_JSON), ageDays = 3),
        Demo("art_demologo", "Wordmark", "svg", listOf(WORDMARK_SVG), ageDays = 4),
        Demo("art_democode", "retry_backoff.kt", "code", listOf(BACKOFF_CODE), ageDays = 6),
    )

    fun details(): List<ArtifactDetail> = demos.map { demo ->
        val updated = NOW - demo.ageDays * DAY_MS
        val versions = demo.versions.indices.reversed().map { index ->
            val number = index + 1
            ArtifactVersionRecord(
                artifactId = demo.id,
                version = number,
                versionId = "${demo.id}_v$number",
                contentSha256 = "sha_${demo.id}_$number",
                rawBytes = demo.versions[index].length.toLong(),
                pinned = number in demo.pinned,
                change = if (number == 1) "Created" else "Updated",
                createdAtMs = updated - (demo.versions.size - number) * 3_600_000L,
            )
        }
        ArtifactDetail(
            artifact = ArtifactRecord(
                artifactId = demo.id,
                title = demo.title,
                kind = demo.kind,
                latestVersion = demo.versions.size,
                latestVersionId = "${demo.id}_v${demo.versions.size}",
                updatedAtMs = updated,
                createdAtMs = updated - demo.versions.size * 3_600_000L,
                starred = demo.starred,
                versionCount = demo.versions.size,
                pinnedCount = demo.pinned.size,
            ),
            versions = versions,
        )
    }

    fun texts(): Map<String, String> = demos.flatMap { demo ->
        demo.versions.mapIndexed { index, text -> "${demo.id}_v${index + 1}" to text }
    }.toMap()
}

private const val REPORT_V1 = "# Release readiness\n\nDraft."
private const val REPORT_V2 = "# Release readiness\n\n- Unit tests: green on preview and dev.\n- Signing: pending."
private const val REPORT_V3 = """# Release readiness

- Unit tests: green on preview, dev and production.
- Signing: Play App Signing continuity confirmed.
- 16 KB alignment: verified.

Next: cut the beta train on Monday."""

private const val DASHBOARD_HTML = """<!doctype html><html><body style="font-family:sans-serif;margin:16px">
<h2>Relay latency</h2><p>p50 42 ms · p95 118 ms</p>
<div style="height:8px;background:#e8eaee;border-radius:4px"><div style="width:62%;height:8px;background:#115ea6;border-radius:4px"></div></div>
</body></html>"""

private const val FLOW_MERMAID = """flowchart LR
  Scan[Scan QR] --> Verify{6-digit code}
  Verify -->|match| Paired[Paired]
  Verify -->|mismatch| Retry[Try again]"""

private const val CHART_JSON = """{"type":"bar","title":"Weekly token use","xKey":"day","valueKey":"tokens","yLabel":"Tokens","data":[{"day":"Mon","tokens":42000},{"day":"Tue","tokens":51000},{"day":"Wed","tokens":38000},{"day":"Thu","tokens":64000},{"day":"Fri","tokens":57000}]}"""

private const val WORDMARK_SVG = """<svg xmlns="http://www.w3.org/2000/svg" width="240" height="80" viewBox="0 0 240 80"><rect width="240" height="80" rx="16" fill="#0d0d0d"/><text x="120" y="52" font-size="36" text-anchor="middle" fill="#ececec" font-family="sans-serif">GOAT</text></svg>"""

private const val BACKOFF_CODE = """fun nextDelayMs(attempt: Int): Long {
    val base = 500L shl attempt.coerceAtMost(5)
    return base.coerceAtMost(15_000L)
}"""
