package si.goat.mobile.features.artifacts

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.ArtifactRecord

/** Canonical 6 artifact export formats matching `goat2-contracts` `ArtifactKind`. */
enum class ArtifactExportFormat(
    val wireKind: String,
    val defaultExtension: String,
    val mimeType: String,
) {
    HTML("html", "html", "text/html"),
    MARKDOWN("markdown", "md", "text/markdown"),
    SVG("svg", "svg", "image/svg+xml"),
    MERMAID("mermaid", "mmd", "text/plain"),
    CHART_JSON("chart_json", "json", "application/json"),
    CODE("code", "txt", "text/plain");

    companion object {
        fun fromWireKind(kind: String): ArtifactExportFormat =
            entries.firstOrNull { it.wireKind.equals(kind.trim(), ignoreCase = true) } ?: CODE

        fun isCanonicalWireKind(kind: String): Boolean =
            entries.any { it.wireKind == kind.trim() }
    }
}

/** Materialized artifact export payload ready for Android share sheet or file export. */
data class ArtifactExportPayload(
    val format: ArtifactExportFormat,
    val fileName: String,
    val mimeType: String,
    val text: String,
    val bytes: ByteArray,
) {
    override fun equals(other: Any?): Boolean =
        this === other || (other is ArtifactExportPayload && format == other.format &&
            fileName == other.fileName && mimeType == other.mimeType && text == other.text &&
            bytes.contentEquals(other.bytes))

    override fun hashCode(): Int {
        var r = format.hashCode()
        r = 31 * r + fileName.hashCode()
        r = 31 * r + mimeType.hashCode()
        r = 31 * r + text.hashCode()
        return 31 * r + bytes.contentHashCode()
    }
}

/** 6-format artifact exporter backed by [RustWave2ArtifactsAdapter.resolveExportSpec]. */
object ArtifactExporter {

    fun export(
        artifact: ArtifactRecord,
        text: String,
        prettyPrintJson: Boolean = false,
        standaloneHtml: Boolean = false,
    ): ArtifactExportPayload {
        val format = ArtifactExportFormat.fromWireKind(artifact.kind)
        val spec = RustWave2ArtifactsAdapter.resolveExportSpec(artifact.title, artifact.kind)
        val normalizedText = normalizeContent(format, text, prettyPrintJson, standaloneHtml)
        return ArtifactExportPayload(
            format = format,
            fileName = spec.filename,
            mimeType = spec.mimeType,
            text = normalizedText,
            bytes = normalizedText.toByteArray(Charsets.UTF_8),
        )
    }

    private fun normalizeContent(
        format: ArtifactExportFormat,
        rawText: String,
        prettyPrintJson: Boolean,
        standaloneHtml: Boolean,
    ): String = when (format) {
        ArtifactExportFormat.HTML -> if (!standaloneHtml) rawText else {
            val t = rawText.trimStart('\uFEFF').trimStart()
            if (t.startsWith("<!doctype", true) || t.startsWith("<html", true)) rawText
            else "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>$rawText</body></html>"
        }
        ArtifactExportFormat.SVG -> rawText.trim()
        ArtifactExportFormat.CHART_JSON -> if (!prettyPrintJson) rawText else runCatching {
            val t = rawText.trim()
            when {
                t.startsWith("{") -> JSONObject(t).toString(2)
                t.startsWith("[") -> JSONArray(t).toString(2)
                else -> rawText
            }
        }.getOrDefault(rawText)
        else -> rawText.replace("\r\n", "\n")
    }
}
