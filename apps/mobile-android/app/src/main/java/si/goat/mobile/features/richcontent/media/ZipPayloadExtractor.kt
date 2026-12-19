package si.goat.mobile.features.richcontent.media

import androidx.annotation.StringRes
import si.goat.mobile.R
import java.io.ByteArrayOutputStream
import java.util.Locale
import java.util.zip.CRC32
import java.util.zip.DataFormatException
import java.util.zip.Inflater

/**
 * Low-level binary helpers, local extra/data-descriptor parsing, and bounded STORE/DEFLATE
 * payload extraction with live CRC-32 verification for [checkZipDirectory] and
 * [readBoundedZipArchive].
 */

internal const val ZIP_METHOD_STORED = 0
internal const val ZIP_METHOD_DEFLATED = 8

internal const val ZIP_FLAG_ENCRYPTED = 0x0001
internal const val ZIP_FLAG_DATA_DESCRIPTOR = 0x0008
internal const val ZIP_FLAG_UTF8 = 0x0800

internal const val DATA_DESCRIPTOR_SIGNATURE: Long = 0x08074b50L
internal const val EXTRA_ZIP64_ID = 0x0001

private const val DATA_DESCRIPTOR_UNSIGNED_32_BYTES = 12L
private const val DATA_DESCRIPTOR_SIGNED_32_BYTES = 16L
private const val DATA_DESCRIPTOR_UNSIGNED_64_BYTES = 20L
private const val DATA_DESCRIPTOR_SIGNED_64_BYTES = 24L

internal data class ParsedDataDescriptor(
    val crc32: Long,
    val byteLength: Long,
)

internal sealed interface LocalExtraResult {
    data class Valid(
        val compressedSize: Long,
        val uncompressedSize: Long,
    ) : LocalExtraResult

    data class Corrupt(@StringRes val reasonRes: Int) : LocalExtraResult
}

internal sealed interface ZipEntryExtractResult {
    data class Ok(
        val bytes: ByteArray,
        val totalExpandedAfter: Long,
    ) : ZipEntryExtractResult

    data class Corrupt(@StringRes val reasonRes: Int) : ZipEntryExtractResult
}

/**
 * Parses a Local File Header's extra fields to resolve optional ZIP64 (`0x0001`) 64-bit sizes
 * and detect whether the local entry declares ZIP64 formatting.
 */
internal fun parseLocalExtraFields(
    bytes: ByteArray,
    extraOffset: Int,
    extraLength: Int,
    rawCompressed: Long,
    rawUncompressed: Long,
): LocalExtraResult {
    var compressedSize = rawCompressed
    var uncompressedSize = rawUncompressed
    var hasZip64Extra = false

    val end = extraOffset + extraLength
    var pos = extraOffset
    while (pos + 4 <= end) {
        val headerId = readUInt16LE(bytes, pos)
        val dataSize = readUInt16LE(bytes, pos + 2)
        val dataStart = pos + 4
        val dataEnd = dataStart + dataSize
        if (dataEnd > end) {
            return LocalExtraResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        if (headerId == EXTRA_ZIP64_ID) {
            hasZip64Extra = true
            var cursor = dataStart
            if (rawUncompressed == 0xFFFFFFFFL) {
                if (cursor + 8 > dataEnd) {
                    return LocalExtraResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val u64 = readRawInt64LE(bytes, cursor)
                if (u64 < 0L) {
                    return LocalExtraResult.Corrupt(R.string.files_zip_error_ratio_limit)
                }
                uncompressedSize = u64
                cursor += 8
            }
            if (rawCompressed == 0xFFFFFFFFL) {
                if (cursor + 8 > dataEnd) {
                    return LocalExtraResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val c64 = readRawInt64LE(bytes, cursor)
                if (c64 < 0L) {
                    return LocalExtraResult.Corrupt(R.string.files_zip_error_ratio_limit)
                }
                compressedSize = c64
            }
        }
        pos = dataEnd
    }

    val needsZip64 = rawCompressed == 0xFFFFFFFFL || rawUncompressed == 0xFFFFFFFFL
    if (needsZip64 && !hasZip64Extra) {
        return LocalExtraResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    return LocalExtraResult.Valid(
        compressedSize = compressedSize,
        uncompressedSize = uncompressedSize,
    )
}

/**
 * Parses a ZIP APPNOTE 4.3.9 data descriptor immediately following compressed payload data
 * when general-purpose bit 3 is set. Supports signed (with `0x08074b50`) and unsigned
 * descriptors in both 32-bit (16/12-byte) and ZIP64 64-bit (24/20-byte) layouts, requiring
 * the descriptor's sizes to match the validated central directory entry.
 */
internal fun parseDataDescriptor(
    bytes: ByteArray,
    descriptorOffset: Long,
    availableBytes: Long,
    expectedCompressedSize: Long,
    expectedUncompressedSize: Long,
): ParsedDataDescriptor? {
    if (descriptorOffset < 0L || availableBytes < DATA_DESCRIPTOR_UNSIGNED_32_BYTES) return null
    if (descriptorOffset > bytes.size.toLong() - availableBytes) return null
    val base = descriptorOffset.toInt()
    val hasSig = readUInt32LE(bytes, base) == DATA_DESCRIPTOR_SIGNATURE

    return when (availableBytes) {
        DATA_DESCRIPTOR_SIGNED_32_BYTES -> {
            if (!hasSig) return null
            val comp = readUInt32LE(bytes, base + 8)
            val uncomp = readUInt32LE(bytes, base + 12)
            if (comp != expectedCompressedSize || uncomp != expectedUncompressedSize) return null
            ParsedDataDescriptor(
                crc32 = readUInt32LE(bytes, base + 4),
                byteLength = DATA_DESCRIPTOR_SIGNED_32_BYTES,
            )
        }

        DATA_DESCRIPTOR_UNSIGNED_32_BYTES -> {
            val comp = readUInt32LE(bytes, base + 4)
            val uncomp = readUInt32LE(bytes, base + 8)
            if (comp != expectedCompressedSize || uncomp != expectedUncompressedSize) return null
            ParsedDataDescriptor(
                crc32 = readUInt32LE(bytes, base),
                byteLength = DATA_DESCRIPTOR_UNSIGNED_32_BYTES,
            )
        }

        DATA_DESCRIPTOR_SIGNED_64_BYTES -> {
            if (!hasSig) return null
            val comp = readRawInt64LE(bytes, base + 8)
            val uncomp = readRawInt64LE(bytes, base + 16)
            if (comp != expectedCompressedSize || uncomp != expectedUncompressedSize) return null
            ParsedDataDescriptor(
                crc32 = readUInt32LE(bytes, base + 4),
                byteLength = DATA_DESCRIPTOR_SIGNED_64_BYTES,
            )
        }

        DATA_DESCRIPTOR_UNSIGNED_64_BYTES -> {
            val comp = readRawInt64LE(bytes, base + 4)
            val uncomp = readRawInt64LE(bytes, base + 12)
            if (comp != expectedCompressedSize || uncomp != expectedUncompressedSize) return null
            ParsedDataDescriptor(
                crc32 = readUInt32LE(bytes, base),
                byteLength = DATA_DESCRIPTOR_UNSIGNED_64_BYTES,
            )
        }

        else -> null
    }
}

/**
 * Extracts one validated entry directly from [bytes] using STORE copy or raw [Inflater]
 * (`nowrap = true`), enforcing entry/total/XML/ratio bounds and live CRC-32 verification
 * against both the central directory CRC-32 and the local/data-descriptor CRC-32.
 */
internal fun extractCheckedZipEntryPayload(
    bytes: ByteArray,
    entry: CheckedZipDirectoryEntry,
    buffer: ByteArray,
    totalExpandedBefore: Long,
    maxEntryBytes: Long,
    maxTotalBytes: Long,
    ratioCeiling: Long,
    xmlEntryMaxBytes: Long,
): ZipEntryExtractResult {
    if (entry.encrypted) {
        return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }
    if (entry.localDataStart < 0L ||
        entry.compressedSize < 0L ||
        entry.localDataStart > bytes.size.toLong() ||
        entry.compressedSize > bytes.size.toLong() - entry.localDataStart
    ) {
        return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    val isDir = entry.isDirectory
    val isXml = entry.normalizedPath.lowercase(Locale.US).endsWith(".xml")
    val entryOut = if (isDir) null else ByteArrayOutputStream()
    val crc = CRC32()
    var entryBytesRead = 0L
    var totalExpanded = totalExpandedBefore

    fun acceptChunk(src: ByteArray, offset: Int, count: Int): Int? {
        if (count <= 0) return null
        entryBytesRead += count
        totalExpanded += count
        if (totalExpanded > maxTotalBytes ||
            totalExpanded > ratioCeiling ||
            entryBytesRead > maxEntryBytes ||
            (isXml && entryBytesRead > xmlEntryMaxBytes)
        ) {
            return R.string.files_zip_error_ratio_limit
        }
        if (isDir) {
            return R.string.files_zip_corrupt_default_reason
        }
        crc.update(src, offset, count)
        entryOut!!.write(src, offset, count)
        return null
    }

    when (entry.compressionMethod) {
        ZIP_METHOD_STORED -> {
            if (entry.compressedSize != entry.uncompressedSize) {
                return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
            var pos = entry.localDataStart.toInt()
            var remaining = entry.compressedSize.toInt()
            while (remaining > 0) {
                val chunk = minOf(remaining, buffer.size)
                val errRes = acceptChunk(bytes, pos, chunk)
                if (errRes != null) return ZipEntryExtractResult.Corrupt(errRes)
                pos += chunk
                remaining -= chunk
            }
        }

        ZIP_METHOD_DEFLATED -> {
            val inflater = Inflater(true)
            try {
                inflater.setInput(bytes, entry.localDataStart.toInt(), entry.compressedSize.toInt())
                while (!inflater.finished()) {
                    val read = inflater.inflate(buffer)
                    if (read > 0) {
                        val errRes = acceptChunk(buffer, 0, read)
                        if (errRes != null) return ZipEntryExtractResult.Corrupt(errRes)
                    } else if (!inflater.finished()) {
                        return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                    }
                }
                if (inflater.remaining != 0 || inflater.bytesRead != entry.compressedSize) {
                    return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
            } catch (_: DataFormatException) {
                return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            } finally {
                inflater.end()
            }
        }

        else -> return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    if (entryBytesRead != entry.uncompressedSize) {
        return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }
    val computedCrc = crc.value
    if (computedCrc != entry.crc32 || computedCrc != entry.localCrc32) {
        return ZipEntryExtractResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    val entryBytes = if (isDir) ByteArray(0) else entryOut!!.toByteArray()
    return ZipEntryExtractResult.Ok(
        bytes = entryBytes,
        totalExpandedAfter = totalExpanded,
    )
}

internal fun readUInt16LE(bytes: ByteArray, offset: Int): Int =
    (bytes[offset].toInt() and 0xFF) or
        ((bytes[offset + 1].toInt() and 0xFF) shl 8)

internal fun readUInt32LE(bytes: ByteArray, offset: Int): Long =
    (bytes[offset].toLong() and 0xFFL) or
        ((bytes[offset + 1].toLong() and 0xFFL) shl 8) or
        ((bytes[offset + 2].toLong() and 0xFFL) shl 16) or
        ((bytes[offset + 3].toLong() and 0xFFL) shl 24)

internal fun readRawInt64LE(bytes: ByteArray, offset: Int): Long {
    var result = 0L
    for (i in 0 until 8) {
        result = result or ((bytes[offset + i].toLong() and 0xFFL) shl (i * 8))
    }
    return result
}
