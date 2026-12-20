package si.goat.mobile.features.artifacts

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.ArtifactRecord
import java.util.Locale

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
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ArtifactExportPayload) return false
        return format == other.format &&
            fileName == other.fileName &&
            mimeType == other.mimeType &&
            text == other.text &&
            bytes.contentEquals(other.bytes)
    }

    override fun hashCode(): Int {
        var result = format.hashCode()
        result = 31 * result + fileName.hashCode()
        result = 31 * result + mimeType.hashCode()
        result = 31 * result + text.hashCode()
        result = 31 * result + bytes.contentHashCode()
        return result
    }
}

private val EXPORT_NON_FILENAME_CHAR = Regex("[^\\p{L}\\p{N}._-]+")

/**
 * 6-format artifact exporter (`html`, `markdown`, `svg`, `mermaid`, `chart_json`, `code`).
 */
object ArtifactExporter {

    fun export(
        artifact: ArtifactRecord,
        text: String,
        prettyPrintJson: Boolean = false,
        standaloneHtml: Boolean = false,
    ): ArtifactExportPayload {
        val format = ArtifactExportFormat.fromWireKind(artifact.kind)
        val normalizedText = normalizeContent(format, text, prettyPrintJson, standaloneHtml)
        val fileName = buildFileName(artifact, format)
        val bytes = normalizedText.toByteArray(Charsets.UTF_8)
        return ArtifactExportPayload(
            format = format,
            fileName = fileName,
            mimeType = format.mimeType,
            text = normalizedText,
            bytes = bytes,
        )
    }

    private fun normalizeContent(
        format: ArtifactExportFormat,
        rawText: String,
        prettyPrintJson: Boolean,
        standaloneHtml: Boolean,
    ): String = when (format) {
        ArtifactExportFormat.HTML -> {
            if (!standaloneHtml) {
                rawText
            } else {
                val trimmed = rawText.trimStart('\uFEFF').trimStart()
                if (trimmed.startsWith("<!doctype", ignoreCase = true) || trimmed.startsWith("<html", ignoreCase = true)) {
                    rawText
                } else {
                    "<!doctype html><html><head><meta charset=\"utf-8\"></head><body>$rawText</body></html>"
                }
            }
        }
        ArtifactExportFormat.MARKDOWN -> rawText.replace("\r\n", "\n")
        ArtifactExportFormat.SVG -> rawText.trim()
        ArtifactExportFormat.MERMAID -> rawText.replace("\r\n", "\n")
        ArtifactExportFormat.CHART_JSON -> {
            if (!prettyPrintJson) {
                rawText
            } else {
                val trimmed = rawText.trim()
                runCatching {
                    when {
                        trimmed.startsWith("{") -> JSONObject(trimmed).toString(2)
                        trimmed.startsWith("[") -> JSONArray(trimmed).toString(2)
                        else -> rawText
                    }
                }.getOrDefault(rawText)
            }
        }
        ArtifactExportFormat.CODE -> rawText.replace("\r\n", "\n")
    }

    private fun buildFileName(artifact: ArtifactRecord, format: ArtifactExportFormat): String {
        val ext = if (format == ArtifactExportFormat.CODE) {
            val lang = artifactLanguage(artifact.kind, artifact.title).lowercase(Locale.ROOT)
            if (lang != "code" && lang.isNotBlank()) lang else format.defaultExtension
        } else {
            format.defaultExtension
        }
        val rawBase = artifact.title.trim()
        val baseWithoutSameExt = if (rawBase.lowercase(Locale.ROOT).endsWith(".$ext")) {
            rawBase.dropLast(ext.length + 1)
        } else {
            rawBase
        }
        val sanitized = EXPORT_NON_FILENAME_CHAR.replace(baseWithoutSameExt, "_")
            .replace(Regex("\\.{2,}"), "_")
            .trim('_', '.', '-')
            .take(100)
            .trim('_', '.', '-')
            .ifEmpty { "artifact" }
        return "$sanitized.$ext"
    }
}
