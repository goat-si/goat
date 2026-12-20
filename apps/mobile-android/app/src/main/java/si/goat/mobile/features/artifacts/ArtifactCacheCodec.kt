package si.goat.mobile.features.artifacts

import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.ArtifactVersionRecord

/**
 * Pure-Kotlin JSON codec for [ArtifactCache] entries. Matches ECMAScript `JSON.stringify` escaping so
 * UTF-8 stored byte counts (including escaped newlines and multi-byte characters) match RN's budget
 * checks without relying on Android `org.json` stubs in JVM unit tests.
 */
internal object ArtifactCacheCodec {

    internal data class TextIndex(
        val keys: List<String>,
        val sizes: List<Int>?,
    )

    fun encodeCachedString(value: String, savedAtMs: Long): String = buildString {
        append("{\"value\":")
        appendJsonString(value)
        append(",\"savedAtMs\":")
        append(savedAtMs)
        append('}')
    }

    fun decodeCachedString(raw: String): CachedEntry<String>? {
        val obj = parseObject(raw) ?: return null
        val value = obj["value"] as? String ?: return null
        val savedAtMs = (obj["savedAtMs"] as? Number)?.toLong() ?: return null
        return CachedEntry(value = value, savedAtMs = savedAtMs)
    }

    fun encodeCachedList(records: List<ArtifactRecord>, savedAtMs: Long): String = buildString {
        append("{\"value\":[")
        records.forEachIndexed { index, record ->
            if (index > 0) append(',')
            appendRecord(record)
        }
        append("],\"savedAtMs\":")
        append(savedAtMs)
        append('}')
    }

    fun decodeCachedList(raw: String): CachedEntry<List<ArtifactRecord>>? {
        val obj = parseObject(raw) ?: return null
        val items = obj["value"] as? List<*> ?: return null
        val savedAtMs = (obj["savedAtMs"] as? Number)?.toLong() ?: return null
        val records = items.map { item ->
            @Suppress("UNCHECKED_CAST")
            decodeRecord(item as? Map<String, Any?> ?: return null) ?: return null
        }
        return CachedEntry(value = records, savedAtMs = savedAtMs)
    }

    fun encodeCachedDetail(detail: ArtifactDetail, savedAtMs: Long): String = buildString {
        append("{\"value\":{\"artifact\":")
        appendRecord(detail.artifact)
        append(",\"versions\":[")
        detail.versions.forEachIndexed { index, version ->
            if (index > 0) append(',')
            appendVersion(version)
        }
        append("]},\"savedAtMs\":")
        append(savedAtMs)
        append('}')
    }

    fun decodeCachedDetail(raw: String): CachedEntry<ArtifactDetail>? {
        val obj = parseObject(raw) ?: return null
        @Suppress("UNCHECKED_CAST")
        val value = obj["value"] as? Map<String, Any?> ?: return null
        val savedAtMs = (obj["savedAtMs"] as? Number)?.toLong() ?: return null
        @Suppress("UNCHECKED_CAST")
        val artifact = decodeRecord(value["artifact"] as? Map<String, Any?> ?: return null) ?: return null
        val versionsRaw = value["versions"] as? List<*> ?: return null
        val versions = versionsRaw.map { item ->
            @Suppress("UNCHECKED_CAST")
            decodeVersion(item as? Map<String, Any?> ?: return null) ?: return null
        }
        return CachedEntry(value = ArtifactDetail(artifact = artifact, versions = versions), savedAtMs = savedAtMs)
    }

    fun encodeStringList(values: List<String>): String = buildString {
        append('[')
        values.forEachIndexed { index, s ->
            if (index > 0) append(',')
            appendJsonString(s)
        }
        append(']')
    }

    fun decodeStringList(raw: String): List<String>? {
        val list = parseValue(raw) as? List<*> ?: return null
        return list.map { it as? String ?: return null }
    }

    fun encodeTextIndex(keys: List<String>, sizes: List<Int>): String = buildString {
        append("{\"keys\":[")
        keys.forEachIndexed { index, key ->
            if (index > 0) append(',')
            appendJsonString(key)
        }
        append("],\"sizes\":[")
        sizes.forEachIndexed { index, size ->
            if (index > 0) append(',')
            append(size)
        }
        append("]}")
    }

    fun decodeTextIndex(raw: String): TextIndex? {
        val obj = parseObject(raw) ?: return null
        val keysRaw = obj["keys"] as? List<*> ?: return null
        val keys = keysRaw.map { it as? String ?: return null }
        val sizesRaw = obj["sizes"] as? List<*>
        val sizes = sizesRaw?.map { (it as? Number)?.toInt() ?: return null }
        return TextIndex(keys = keys, sizes = sizes)
    }

    private fun StringBuilder.appendRecord(record: ArtifactRecord) {
        append("{\"artifactId\":")
        appendJsonString(record.artifactId)
        append(",\"title\":")
        appendJsonString(record.title)
        append(",\"kind\":")
        appendJsonString(record.kind)
        append(",\"latestVersion\":")
        append(record.latestVersion)
        append(",\"latestVersionId\":")
        appendJsonString(record.latestVersionId)
        append(",\"updatedAtMs\":")
        append(record.updatedAtMs)
        append(",\"createdAtMs\":")
        append(record.createdAtMs)
        append(",\"starred\":")
        append(record.starred)
        if (record.versionCount != null) {
            append(",\"versionCount\":")
            append(record.versionCount)
        }
        if (record.pinnedCount != null) {
            append(",\"pinnedCount\":")
            append(record.pinnedCount)
        }
        append('}')
    }

    private fun decodeRecord(map: Map<String, Any?>): ArtifactRecord? {
        return ArtifactRecord(
            artifactId = map["artifactId"] as? String ?: return null,
            title = map["title"] as? String ?: return null,
            kind = map["kind"] as? String ?: return null,
            latestVersion = (map["latestVersion"] as? Number)?.toInt() ?: return null,
            latestVersionId = map["latestVersionId"] as? String ?: return null,
            updatedAtMs = (map["updatedAtMs"] as? Number)?.toLong() ?: return null,
            createdAtMs = (map["createdAtMs"] as? Number)?.toLong() ?: return null,
            starred = (map["starred"] as? Boolean) ?: false,
            versionCount = (map["versionCount"] as? Number)?.toInt(),
            pinnedCount = (map["pinnedCount"] as? Number)?.toInt(),
        )
    }

    private fun StringBuilder.appendVersion(version: ArtifactVersionRecord) {
        append("{\"artifactId\":")
        appendJsonString(version.artifactId)
        append(",\"version\":")
        append(version.version)
        append(",\"versionId\":")
        appendJsonString(version.versionId)
        append(",\"contentSha256\":")
        appendJsonString(version.contentSha256)
        append(",\"rawBytes\":")
        append(version.rawBytes)
        append(",\"pinned\":")
        append(version.pinned)
        append(",\"change\":")
        appendJsonString(version.change)
        append(",\"createdAtMs\":")
        append(version.createdAtMs)
        append('}')
    }

    private fun decodeVersion(map: Map<String, Any?>): ArtifactVersionRecord? {
        return ArtifactVersionRecord(
            artifactId = map["artifactId"] as? String ?: return null,
            version = (map["version"] as? Number)?.toInt() ?: return null,
            versionId = map["versionId"] as? String ?: return null,
            contentSha256 = map["contentSha256"] as? String ?: return null,
            rawBytes = (map["rawBytes"] as? Number)?.toLong() ?: return null,
            pinned = map["pinned"] as? Boolean ?: return null,
            change = map["change"] as? String ?: return null,
            createdAtMs = (map["createdAtMs"] as? Number)?.toLong() ?: return null,
        )
    }

    private fun StringBuilder.appendJsonString(value: String) {
        append('"')
        for (i in value.indices) {
            when (val ch = value[i]) {
                '"' -> append("\\\"")
                '\\' -> append("\\\\")
                '\b' -> append("\\b")
                '\u000C' -> append("\\f")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> if (ch.code < 0x20) {
                    append("\\u")
                    append(ch.code.toString(16).padStart(4, '0'))
                } else {
                    append(ch)
                }
            }
        }
        append('"')
    }

    @Suppress("UNCHECKED_CAST")
    private fun parseObject(raw: String): Map<String, Any?>? = parseValue(raw) as? Map<String, Any?>

    private fun parseValue(raw: String): Any? = runCatching {
        val parser = JsonParser(raw)
        val result = parser.readValue()
        parser.skipWhitespace()
        if (parser.isAtEnd()) result else null
    }.getOrNull()

    private class JsonParser(private val src: String) {
        private var pos = 0

        fun isAtEnd(): Boolean = pos >= src.length

        fun skipWhitespace() {
            while (pos < src.length && src[pos].isWhitespace()) pos++
        }

        fun readValue(): Any? {
            skipWhitespace()
            if (pos >= src.length) error("EOF")
            return when (src[pos]) {
                '{' -> readObject()
                '[' -> readArray()
                '"' -> readString()
                't' -> readLiteral("true", true)
                'f' -> readLiteral("false", false)
                'n' -> readLiteral("null", null)
                else -> readNumber()
            }
        }

        private fun readObject(): Map<String, Any?> {
            pos++ // '{'
            skipWhitespace()
            val map = linkedMapOf<String, Any?>()
            if (pos < src.length && src[pos] == '}') {
                pos++
                return map
            }
            while (true) {
                skipWhitespace()
                val key = readString()
                skipWhitespace()
                if (pos >= src.length || src[pos] != ':') error("Expected ':'")
                pos++
                map[key] = readValue()
                skipWhitespace()
                if (pos >= src.length) error("Unterminated object")
                when (src[pos]) {
                    ',' -> pos++
                    '}' -> {
                        pos++
                        return map
                    }
                    else -> error("Expected ',' or '}'")
                }
            }
        }

        private fun readArray(): List<Any?> {
            pos++ // '['
            skipWhitespace()
            val list = mutableListOf<Any?>()
            if (pos < src.length && src[pos] == ']') {
                pos++
                return list
            }
            while (true) {
                list.add(readValue())
                skipWhitespace()
                if (pos >= src.length) error("Unterminated array")
                when (src[pos]) {
                    ',' -> pos++
                    ']' -> {
                        pos++
                        return list
                    }
                    else -> error("Expected ',' or ']'")
                }
            }
        }

        private fun readString(): String {
            if (pos >= src.length || src[pos] != '"') error("Expected '\"'")
            pos++
            val sb = StringBuilder()
            while (pos < src.length) {
                when (val ch = src[pos++]) {
                    '"' -> return sb.toString()
                    '\\' -> {
                        if (pos >= src.length) error("Unterminated escape")
                        when (val esc = src[pos++]) {
                            '"' -> sb.append('"')
                            '\\' -> sb.append('\\')
                            '/' -> sb.append('/')
                            'b' -> sb.append('\b')
                            'f' -> sb.append('\u000C')
                            'n' -> sb.append('\n')
                            'r' -> sb.append('\r')
                            't' -> sb.append('\t')
                            'u' -> {
                                if (pos + 4 > src.length) error("Short unicode escape")
                                val hex = src.substring(pos, pos + 4)
                                sb.append(hex.toInt(16).toChar())
                                pos += 4
                            }
                            else -> error("Invalid escape $esc")
                        }
                    }
                    else -> sb.append(ch)
                }
            }
            error("Unterminated string")
        }

        private fun readLiteral(token: String, value: Any?): Any? {
            if (!src.startsWith(token, pos)) error("Expected $token")
            pos += token.length
            return value
        }

        private fun readNumber(): Number {
            val start = pos
            if (pos < src.length && src[pos] == '-') pos++
            while (pos < src.length && src[pos].isDigit()) pos++
            var isFloat = false
            if (pos < src.length && src[pos] == '.') {
                isFloat = true
                pos++
                while (pos < src.length && src[pos].isDigit()) pos++
            }
            if (pos < src.length && (src[pos] == 'e' || src[pos] == 'E')) {
                isFloat = true
                pos++
                if (pos < src.length && (src[pos] == '+' || src[pos] == '-')) pos++
                while (pos < src.length && src[pos].isDigit()) pos++
            }
            val token = src.substring(start, pos)
            return if (isFloat) token.toDouble() else token.toLong()
        }
    }
}
