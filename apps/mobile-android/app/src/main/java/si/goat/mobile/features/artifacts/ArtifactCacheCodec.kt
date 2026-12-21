package si.goat.mobile.features.artifacts

import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactVersionRecord
import si.goat.mobile.navigation.CompactJson
import si.goat.mobile.navigation.CompactJson.appendQuoted

/**
 * Pure-Kotlin JSON codec for [ArtifactCache] entries backed by shared [CompactJson].
 * Matches ECMAScript `JSON.stringify` escaping so UTF-8 stored byte counts stay identical to RN
 * in pure-JVM unit tests where Android `org.json` stubs are inactive.
 */
internal object ArtifactCacheCodec {

    internal data class TextIndex(val keys: List<String>, val sizes: List<Int>?)

    fun encodeCachedString(value: String, savedAtMs: Long): String = buildString {
        append("{\"value\":").appendQuoted(value).append(",\"savedAtMs\":").append(savedAtMs).append('}')
    }

    fun decodeCachedString(raw: String): CachedEntry<String>? {
        val obj = CompactJson.parseObject(raw) ?: return null
        val value = obj["value"] as? String ?: return null
        val savedAtMs = (obj["savedAtMs"] as? Number)?.toLong() ?: return null
        return CachedEntry(value, savedAtMs)
    }

    fun encodeCachedList(records: List<ArtifactRecord>, savedAtMs: Long): String = buildString {
        append("{\"value\":[")
        records.forEachIndexed { idx, rec -> if (idx > 0) append(','); appendRecord(rec) }
        append("],\"savedAtMs\":").append(savedAtMs).append('}')
    }

    @Suppress("UNCHECKED_CAST")
    fun decodeCachedList(raw: String): CachedEntry<List<ArtifactRecord>>? {
        val obj = CompactJson.parseObject(raw) ?: return null
        val items = obj["value"] as? List<*> ?: return null
        val savedAtMs = (obj["savedAtMs"] as? Number)?.toLong() ?: return null
        val records = items.map { decodeRecord(it as? Map<String, Any?> ?: return null) ?: return null }
        return CachedEntry(records, savedAtMs)
    }

    fun encodeCachedDetail(detail: ArtifactDetail, savedAtMs: Long): String = buildString {
        append("{\"value\":{\"artifact\":")
        appendRecord(detail.artifact)
        append(",\"versions\":[")
        detail.versions.forEachIndexed { idx, v -> if (idx > 0) append(','); appendVersion(v) }
        append("]},\"savedAtMs\":").append(savedAtMs).append('}')
    }

    @Suppress("UNCHECKED_CAST")
    fun decodeCachedDetail(raw: String): CachedEntry<ArtifactDetail>? {
        val obj = CompactJson.parseObject(raw) ?: return null
        val value = obj["value"] as? Map<String, Any?> ?: return null
        val savedAtMs = (obj["savedAtMs"] as? Number)?.toLong() ?: return null
        val artifact = decodeRecord(value["artifact"] as? Map<String, Any?> ?: return null) ?: return null
        val versionsRaw = value["versions"] as? List<*> ?: return null
        val versions = versionsRaw.map { decodeVersion(it as? Map<String, Any?> ?: return null) ?: return null }
        return CachedEntry(ArtifactDetail(artifact, versions), savedAtMs)
    }

    fun encodeStringList(values: List<String>): String = buildString {
        append('[')
        values.forEachIndexed { idx, s -> if (idx > 0) append(','); appendQuoted(s) }
        append(']')
    }

    fun decodeStringList(raw: String): List<String>? =
        (CompactJson.parseValue(raw) as? List<*>)?.map { it as? String ?: return null }

    fun encodeTextIndex(keys: List<String>, sizes: List<Int>): String = buildString {
        append("{\"keys\":[")
        keys.forEachIndexed { idx, k -> if (idx > 0) append(','); appendQuoted(k) }
        append("],\"sizes\":[")
        sizes.forEachIndexed { idx, sz -> if (idx > 0) append(','); append(sz) }
        append("]}")
    }

    fun decodeTextIndex(raw: String): TextIndex? {
        val obj = CompactJson.parseObject(raw) ?: return null
        val keys = (obj["keys"] as? List<*>)?.map { it as? String ?: return null } ?: return null
        val sizes = (obj["sizes"] as? List<*>)?.map { (it as? Number)?.toInt() ?: return null }
        return TextIndex(keys, sizes)
    }

    private fun StringBuilder.appendRecord(r: ArtifactRecord) {
        append("{\"artifactId\":").appendQuoted(r.artifactId)
            .append(",\"title\":").appendQuoted(r.title)
            .append(",\"kind\":").appendQuoted(r.kind)
            .append(",\"latestVersion\":").append(r.latestVersion)
            .append(",\"latestVersionId\":").appendQuoted(r.latestVersionId)
            .append(",\"updatedAtMs\":").append(r.updatedAtMs)
            .append(",\"createdAtMs\":").append(r.createdAtMs)
            .append(",\"starred\":").append(r.starred)
        r.versionCount?.let { append(",\"versionCount\":").append(it) }
        r.pinnedCount?.let { append(",\"pinnedCount\":").append(it) }
        append('}')
    }

    private fun decodeRecord(m: Map<String, Any?>): ArtifactRecord? {
        return ArtifactRecord(
            artifactId = m["artifactId"] as? String ?: return null,
            title = m["title"] as? String ?: return null,
            kind = m["kind"] as? String ?: return null,
            latestVersion = (m["latestVersion"] as? Number)?.toInt() ?: return null,
            latestVersionId = m["latestVersionId"] as? String ?: return null,
            updatedAtMs = (m["updatedAtMs"] as? Number)?.toLong() ?: return null,
            createdAtMs = (m["createdAtMs"] as? Number)?.toLong() ?: return null,
            starred = (m["starred"] as? Boolean) ?: false,
            versionCount = (m["versionCount"] as? Number)?.toInt(),
            pinnedCount = (m["pinnedCount"] as? Number)?.toInt(),
        )
    }

    private fun StringBuilder.appendVersion(v: ArtifactVersionRecord) {
        append("{\"artifactId\":").appendQuoted(v.artifactId)
            .append(",\"version\":").append(v.version)
            .append(",\"versionId\":").appendQuoted(v.versionId)
            .append(",\"contentSha256\":").appendQuoted(v.contentSha256)
            .append(",\"rawBytes\":").append(v.rawBytes)
            .append(",\"pinned\":").append(v.pinned)
            .append(",\"change\":").appendQuoted(v.change)
            .append(",\"createdAtMs\":").append(v.createdAtMs).append('}')
    }

    private fun decodeVersion(m: Map<String, Any?>): ArtifactVersionRecord? {
        return ArtifactVersionRecord(
            artifactId = m["artifactId"] as? String ?: return null,
            version = (m["version"] as? Number)?.toInt() ?: return null,
            versionId = m["versionId"] as? String ?: return null,
            contentSha256 = m["contentSha256"] as? String ?: return null,
            rawBytes = (m["rawBytes"] as? Number)?.toLong() ?: return null,
            pinned = m["pinned"] as? Boolean ?: return null,
            change = m["change"] as? String ?: return null,
            createdAtMs = (m["createdAtMs"] as? Number)?.toLong() ?: return null,
        )
    }
}
