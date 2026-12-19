package si.goat.mobile.features.richcontent.media

import androidx.annotation.StringRes
import si.goat.mobile.R

/**
 * EOCD / ZIP64 locator / Central Directory extra-field parsers shared by [checkZipDirectory].
 */

internal const val EOCD_MIN_SIZE = 22

private const val EOCD_SIGNATURE: Long = 0x06054b50L
private const val ZIP64_EOCD_SIGNATURE: Long = 0x06064b50L
private const val ZIP64_LOCATOR_SIGNATURE: Long = 0x07064b50L

private const val EOCD_MAX_SEARCH_WINDOW = 65557 // 22 + 65535 max comment length
private const val ZIP64_LOCATOR_SIZE = 20
private const val ZIP64_RECORD_MIN_SIZE = 56
private const val ZIP64_RECORD_FIXED_BODY_SIZE = 44L

private const val EXTRA_UNICODE_PATH_ID = 0x7075

internal data class ParsedEocd(
    val expectedCount: Int,
    val directoryOffset: Long,
    val directorySize: Long,
    val directoryEnd: Long,
)

internal sealed interface EocdParseResult {
    data class Valid(val eocd: ParsedEocd) : EocdParseResult
    data class Corrupt(@StringRes val reasonRes: Int) : EocdParseResult
}

internal sealed interface ExtraFieldsResult {
    data class Valid(
        val uncompressedSize: Long,
        val compressedSize: Long,
        val localHeaderOffset: Long,
        val diskStart: Int,
        val unicodePath: String?,
    ) : ExtraFieldsResult

    data class Corrupt(@StringRes val reasonRes: Int) : ExtraFieldsResult
}

internal fun findAndValidateEocd(bytes: ByteArray, maxEntries: Int): EocdParseResult {
    val minOffset = maxOf(0, bytes.size - EOCD_MAX_SEARCH_WINDOW)
    for (offset in (bytes.size - EOCD_MIN_SIZE) downTo minOffset) {
        if (readUInt32LE(bytes, offset) != EOCD_SIGNATURE) continue
        val commentLength = readUInt16LE(bytes, offset + 20)
        if (offset + EOCD_MIN_SIZE + commentLength != bytes.size) {
            return EocdParseResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }

        val diskNumber = readUInt16LE(bytes, offset + 4)
        val cdStartDisk = readUInt16LE(bytes, offset + 6)
        val entriesOnDisk = readUInt16LE(bytes, offset + 8)
        var count = readUInt16LE(bytes, offset + 10)
        var directorySize = readUInt32LE(bytes, offset + 12)
        var directoryOffset = readUInt32LE(bytes, offset + 16)
        var directoryEnd = offset.toLong()

        val isZip64 = diskNumber == 0xFFFF ||
            cdStartDisk == 0xFFFF ||
            entriesOnDisk == 0xFFFF ||
            count == 0xFFFF ||
            directorySize == 0xFFFFFFFFL ||
            directoryOffset == 0xFFFFFFFFL

        if (isZip64) {
            val locator = offset - ZIP64_LOCATOR_SIZE
            val record = locator - ZIP64_RECORD_MIN_SIZE
            for (candidate in (bytes.size - 4) downTo (locator + 1)) {
                if (candidate >= 0 && readUInt32LE(bytes, candidate) == ZIP64_LOCATOR_SIGNATURE) {
                    return EocdParseResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
            }
            if (record < 0 ||
                readUInt32LE(bytes, locator) != ZIP64_LOCATOR_SIGNATURE ||
                readUInt32LE(bytes, record) != ZIP64_EOCD_SIGNATURE ||
                readRawInt64LE(bytes, record + 4) != ZIP64_RECORD_FIXED_BODY_SIZE ||
                readUInt32LE(bytes, record + 16) != 0L ||
                readUInt32LE(bytes, record + 20) != 0L ||
                readUInt32LE(bytes, locator + 4) != 0L ||
                readUInt32LE(bytes, locator + 16) != 1L ||
                readRawInt64LE(bytes, locator + 8) != record.toLong()
            ) {
                return EocdParseResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
            val recordsOnDisk = readRawInt64LE(bytes, record + 24)
            val records = readRawInt64LE(bytes, record + 32)
            val size = readRawInt64LE(bytes, record + 40)
            val start = readRawInt64LE(bytes, record + 48)
            if (records < 0L ||
                recordsOnDisk != records ||
                size < 0L ||
                start < 0L ||
                records > maxEntries.toLong() ||
                size > record.toLong() ||
                start > record.toLong() ||
                start + size != record.toLong()
            ) {
                val reason = if (records > maxEntries.toLong() || records < 0L) {
                    R.string.files_zip_error_too_many_entries
                } else {
                    R.string.files_zip_corrupt_default_reason
                }
                return EocdParseResult.Corrupt(reason)
            }
            count = records.toInt()
            directorySize = size
            directoryOffset = start
            directoryEnd = record.toLong()
        } else if (diskNumber != 0 || cdStartDisk != 0 || entriesOnDisk != count) {
            return EocdParseResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }

        if (count > maxEntries) {
            return EocdParseResult.Corrupt(R.string.files_zip_error_too_many_entries)
        }
        if (directorySize > directoryEnd ||
            directoryOffset > directoryEnd - directorySize ||
            directoryOffset + directorySize != directoryEnd
        ) {
            return EocdParseResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        return EocdParseResult.Valid(
            ParsedEocd(
                expectedCount = count,
                directoryOffset = directoryOffset,
                directorySize = directorySize,
                directoryEnd = directoryEnd,
            ),
        )
    }
    return EocdParseResult.Corrupt(R.string.files_zip_corrupt_default_reason)
}

internal fun parseEntryExtraFields(
    bytes: ByteArray,
    extraOffset: Int,
    extraLength: Int,
    rawUncompressed: Long,
    rawCompressed: Long,
    rawLocalHeaderOffset: Long,
    rawDiskStart: Int,
): ExtraFieldsResult {
    var uncompressedSize = rawUncompressed
    var compressedSize = rawCompressed
    var localHeaderOffset = rawLocalHeaderOffset
    var diskStart = rawDiskStart
    var unicodePath: String? = null
    var sawZip64Extra = false

    val end = extraOffset + extraLength
    var pos = extraOffset
    while (pos + 4 <= end) {
        val headerId = readUInt16LE(bytes, pos)
        val dataSize = readUInt16LE(bytes, pos + 2)
        val dataStart = pos + 4
        val dataEnd = dataStart + dataSize
        if (dataEnd > end) {
            return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        if (headerId == EXTRA_ZIP64_ID) {
            sawZip64Extra = true
            var cursor = dataStart
            if (rawUncompressed == 0xFFFFFFFFL) {
                if (cursor + 8 > dataEnd) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val u64 = readRawInt64LE(bytes, cursor)
                if (u64 < 0L) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_error_ratio_limit)
                }
                uncompressedSize = u64
                cursor += 8
            }
            if (rawCompressed == 0xFFFFFFFFL) {
                if (cursor + 8 > dataEnd) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val c64 = readRawInt64LE(bytes, cursor)
                if (c64 < 0L) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_error_ratio_limit)
                }
                compressedSize = c64
                cursor += 8
            }
            if (rawLocalHeaderOffset == 0xFFFFFFFFL) {
                if (cursor + 8 > dataEnd) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val o64 = readRawInt64LE(bytes, cursor)
                if (o64 < 0L) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_error_ratio_limit)
                }
                localHeaderOffset = o64
                cursor += 8
            }
            if (rawDiskStart == 0xFFFF) {
                if (cursor + 4 > dataEnd) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                val d32 = readUInt32LE(bytes, cursor)
                if (d32 > Int.MAX_VALUE.toLong()) {
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
                }
                diskStart = d32.toInt()
            }
        } else if (headerId == EXTRA_UNICODE_PATH_ID) {
            if (dataSize < 5 || (bytes[dataStart].toInt() and 0xFF) != 1) {
                return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
            val decoded = decodeUtf8Strict(bytes, dataStart + 5, dataSize - 5)
                ?: return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            unicodePath = decoded
        }
        pos = dataEnd
    }

    val needsZip64Extra = rawUncompressed == 0xFFFFFFFFL ||
        rawCompressed == 0xFFFFFFFFL ||
        rawLocalHeaderOffset == 0xFFFFFFFFL ||
        rawDiskStart == 0xFFFF
    if (needsZip64Extra && !sawZip64Extra) {
        return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    return ExtraFieldsResult.Valid(
        uncompressedSize = uncompressedSize,
        compressedSize = compressedSize,
        localHeaderOffset = localHeaderOffset,
        diskStart = diskStart,
        unicodePath = unicodePath,
    )
}
