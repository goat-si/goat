package si.goat.mobile.features.richcontent.media

import androidx.annotation.StringRes
import si.goat.mobile.R
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.Locale

/**
 * Hostile-input-hardened ZIP EOCD, ZIP64, and Central Directory validator.
 *
 * Parity references:
 * - RN `packages/goat2-client/src/shared/zipDirectory.ts` (`checkZipDirectory`)
 * - RN `packages/goat2-client/src/shared/zipArchiveSafety.ts`
 */

private const val EOCD_SIGNATURE: Long = 0x06054b50L
private const val ZIP64_EOCD_SIGNATURE: Long = 0x06064b50L
private const val ZIP64_LOCATOR_SIGNATURE: Long = 0x07064b50L
private const val CD_ENTRY_SIGNATURE: Long = 0x02014b50L
private const val LFH_SIGNATURE: Long = 0x04034b50L

private const val EOCD_MIN_SIZE = 22
private const val EOCD_MAX_SEARCH_WINDOW = 65557 // 22 + 65535 max comment length
private const val ZIP64_LOCATOR_SIZE = 20
private const val ZIP64_RECORD_MIN_SIZE = 56
private const val ZIP64_RECORD_FIXED_BODY_SIZE = 44L
private const val CD_HEADER_SIZE = 46
private const val LFH_HEADER_SIZE = 30

private const val EXTRA_ZIP64_ID = 0x0001
private const val EXTRA_UNICODE_PATH_ID = 0x7075

private const val CP437_HIGH_BYTES =
    "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒ" +
        "áíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐" +
        "└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀" +
        "αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u00a0"

/** One validated Central Directory entry returned by [checkZipDirectory]. */
data class CheckedZipDirectoryEntry(
    val headerRawName: String,
    val rawName: String,
    val normalizedPath: String,
    val isDirectory: Boolean,
    val compressedSize: Long,
    val uncompressedSize: Long,
    val localHeaderOffset: Long,
    val localDataEnd: Long,
    val encrypted: Boolean,
)

sealed interface ZipDirectoryCheckResult {
    data class Valid(val entries: List<CheckedZipDirectoryEntry>) : ZipDirectoryCheckResult
    data object TooLarge : ZipDirectoryCheckResult
    data class Corrupt(
        @StringRes val reasonRes: Int,
        val rawReason: String? = null,
    ) : ZipDirectoryCheckResult
}

/**
 * Returns true if ZIP central-directory [externalAttributes] encode a Unix symlink (`0o120000`)
 * or special FIFO/device/socket file (`zipArchiveSafety.ts:240-250`).
 */
fun isZipUnixSymlinkOrSpecial(externalAttributes: Long): Boolean {
    val mode = ((externalAttributes ushr 16) and 0xF000L).toInt()
    return mode == 0xA000 || // symlink (0o120000)
        mode == 0x1000 || // FIFO (0o010000)
        mode == 0x2000 || // char device (0o020000)
        mode == 0x6000 || // block device (0o060000)
        mode == 0xC000 // socket (0o140000)
}

/**
 * Returns true when [uncompressedBytes] exceeds the compression-ratio bomb threshold
 * (`zipArchiveSafety.ts:253-260`).
 */
fun isZipRatioBomb(
    compressedBytes: Long,
    uncompressedBytes: Long,
    maxRatio: Long = ARCHIVE_MAX_RATIO,
    ratioFloor: Long = ARCHIVE_RATIO_FLOOR,
): Boolean {
    if (uncompressedBytes <= 0L) return false
    if (compressedBytes <= 0L) return true
    val scaled = if (maxRatio > 0L && compressedBytes > Long.MAX_VALUE / maxRatio) {
        Long.MAX_VALUE
    } else {
        compressedBytes * maxRatio
    }
    val ceiling = maxOf(ratioFloor, scaled)
    return uncompressedBytes > ceiling
}

/** Strict UTF-8 decoder returning null on any malformed sequence (`zipArchiveSafety.ts:57-97`). */
internal fun decodeUtf8Strict(
    bytes: ByteArray,
    offset: Int = 0,
    length: Int = bytes.size - offset,
): String? {
    if (offset < 0 || length < 0 || offset > bytes.size - length) return null
    return try {
        StandardCharsets.UTF_8.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes, offset, length))
            .toString()
    } catch (_: CharacterCodingException) {
        null
    }
}

/** Decodes raw ZIP entry name bytes as strict UTF-8, falling back to CP437 (`zipArchiveSafety.ts:100-108`). */
internal fun decodeZipEntryBytes(
    bytes: ByteArray,
    offset: Int = 0,
    length: Int = bytes.size - offset,
): String {
    val utf8 = decodeUtf8Strict(bytes, offset, length)
    if (utf8 != null) return utf8
    val sb = StringBuilder(length)
    for (i in 0 until length) {
        val b = bytes[offset + i].toInt() and 0xFF
        sb.append(if (b < 128) b.toChar() else CP437_HIGH_BYTES[b - 128])
    }
    return sb.toString()
}

private data class ParsedEocd(
    val expectedCount: Int,
    val directoryOffset: Long,
    val directorySize: Long,
    val directoryEnd: Long,
)

private sealed interface EocdParseResult {
    data class Valid(val eocd: ParsedEocd) : EocdParseResult
    data class Corrupt(@StringRes val reasonRes: Int) : EocdParseResult
}

private sealed interface ExtraFieldsResult {
    data class Valid(
        val uncompressedSize: Long,
        val compressedSize: Long,
        val localHeaderOffset: Long,
        val diskStart: Int,
        val unicodePath: String?,
    ) : ExtraFieldsResult

    data class Corrupt(@StringRes val reasonRes: Int) : ExtraFieldsResult
}

/**
 * Validates a ZIP archive's EOCD (bounded backward search), ZIP64 directory (single-disk standard
 * records matching RN `zipDirectory.ts`), central-directory bounds, counts, extra fields
 * (`0x0001` ZIP64 and `0x7075` Info-ZIP Unicode Path), Unix symlink/special modes, path safety and
 * collisions, STORE/zero-compressed/ratio anomalies, and local-header offset and name integrity
 * BEFORE [java.util.zip.ZipInputStream] inflates any payload.
 */
fun checkZipDirectory(
    bytes: ByteArray,
    maxArchiveBytes: Long = ARCHIVE_MAX_BYTES,
    maxEntryBytes: Long = ARCHIVE_ENTRY_MAX_BYTES,
    maxEntries: Int = ARCHIVE_MAX_ENTRIES,
    maxTotalBytes: Long = ARCHIVE_MAX_BYTES,
    maxRatio: Long = ARCHIVE_MAX_RATIO,
    ratioFloor: Long = ARCHIVE_RATIO_FLOOR,
    xmlEntryMaxBytes: Long = ARCHIVE_XML_ENTRY_MAX_BYTES,
): ZipDirectoryCheckResult {
    if (bytes.size.toLong() > maxArchiveBytes) {
        return ZipDirectoryCheckResult.TooLarge
    }
    if (bytes.size < EOCD_MIN_SIZE) {
        return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    val eocd = when (val parsed = findAndValidateEocd(bytes, maxEntries)) {
        is EocdParseResult.Valid -> parsed.eocd
        is EocdParseResult.Corrupt -> return ZipDirectoryCheckResult.Corrupt(parsed.reasonRes)
    }

    val ratioCeiling = maxOf(ratioFloor, maxOf(1L, bytes.size.toLong()) * maxRatio)
    val checked = ArrayList<CheckedZipDirectoryEntry>(minOf(eocd.expectedCount, maxEntries))
    val seenAny = HashMap<String, Boolean>()
    val seenFiles = HashSet<String>()
    val seenDirs = HashSet<String>()

    var offset = eocd.directoryOffset
    var records = 0
    var totalUncompressed = 0L

    while (offset < eocd.directoryEnd) {
        if (offset + CD_HEADER_SIZE > eocd.directoryEnd ||
            readUInt32LE(bytes, offset.toInt()) != CD_ENTRY_SIGNATURE
        ) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        records++
        if (records > maxEntries) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_error_too_many_entries)
        }

        val base = offset.toInt()
        val flags = readUInt16LE(bytes, base + 8)
        val method = readUInt16LE(bytes, base + 10)
        val rawCompressed = readUInt32LE(bytes, base + 20)
        val rawUncompressed = readUInt32LE(bytes, base + 24)
        val nameLength = readUInt16LE(bytes, base + 28)
        val extraLength = readUInt16LE(bytes, base + 30)
        val commentLength = readUInt16LE(bytes, base + 32)
        val rawDiskStart = readUInt16LE(bytes, base + 34)
        val externalAttributes = readUInt32LE(bytes, base + 38)
        val rawLocalHeaderOffset = readUInt32LE(bytes, base + 42)

        if (nameLength > ARCHIVE_MAX_PATH_LENGTH) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_error_path_too_long)
        }
        val nameStart = base + CD_HEADER_SIZE
        val extraStart = nameStart + nameLength
        val nextOffset = extraStart.toLong() + extraLength.toLong() + commentLength.toLong()
        if (nextOffset > eocd.directoryEnd) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }

        if (isZipUnixSymlinkOrSpecial(externalAttributes)) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }

        val extra = when (
            val parsedExtra = parseEntryExtraFields(
                bytes = bytes,
                extraOffset = extraStart,
                extraLength = extraLength,
                rawUncompressed = rawUncompressed,
                rawCompressed = rawCompressed,
                rawLocalHeaderOffset = rawLocalHeaderOffset,
                rawDiskStart = rawDiskStart,
            )
        ) {
            is ExtraFieldsResult.Valid -> parsedExtra
            is ExtraFieldsResult.Corrupt -> return ZipDirectoryCheckResult.Corrupt(parsedExtra.reasonRes)
        }

        if (extra.diskStart != 0) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }

        val headerRawName = decodeZipEntryBytes(bytes, nameStart, nameLength)
        val rawCheck = validateArchiveEntryPath(headerRawName)
        if (rawCheck is ArchivePathValidationResult.Invalid) {
            return ZipDirectoryCheckResult.Corrupt(rawCheck.reasonRes)
        }
        val validRaw = rawCheck as ArchivePathValidationResult.Valid

        var effectiveCheck = validRaw
        var effectiveRawName = headerRawName
        if (extra.unicodePath != null) {
            val uniCheck = validateArchiveEntryPath(extra.unicodePath)
            if (uniCheck is ArchivePathValidationResult.Invalid) {
                return ZipDirectoryCheckResult.Corrupt(uniCheck.reasonRes)
            }
            val validUni = uniCheck as ArchivePathValidationResult.Valid
            if (validUni.isDirectory != validRaw.isDirectory) {
                return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
            effectiveCheck = validUni
            effectiveRawName = extra.unicodePath
        }

        val isDir = effectiveCheck.isDirectory
        val isXml = effectiveCheck.normalized.lowercase(Locale.US).endsWith(".xml")
        if (method == 0 && extra.compressedSize != extra.uncompressedSize) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        if (extra.compressedSize == 0L && extra.uncompressedSize > 0L) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_error_ratio_limit)
        }
        if (extra.uncompressedSize > maxTotalBytes ||
            extra.uncompressedSize > maxEntryBytes ||
            (isXml && extra.uncompressedSize > xmlEntryMaxBytes) ||
            isZipRatioBomb(extra.compressedSize, extra.uncompressedSize, maxRatio, ratioFloor)
        ) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_error_ratio_limit)
        }
        if (isDir && extra.uncompressedSize > 0L) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        if (extra.uncompressedSize > maxTotalBytes - totalUncompressed) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_error_ratio_limit)
        }
        totalUncompressed += extra.uncompressedSize
        if (totalUncompressed > maxTotalBytes || totalUncompressed > ratioCeiling) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_error_ratio_limit)
        }

        // Validate the local file header referenced by this central directory record.
        val lfhOffset = extra.localHeaderOffset
        if (lfhOffset < 0L || lfhOffset + LFH_HEADER_SIZE > eocd.directoryOffset) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val lfhBase = lfhOffset.toInt()
        if (readUInt32LE(bytes, lfhBase) != LFH_SIGNATURE) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        if (readUInt16LE(bytes, lfhBase + 8) != method) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val lfhNameLen = readUInt16LE(bytes, lfhBase + 26)
        val lfhExtraLen = readUInt16LE(bytes, lfhBase + 28)
        val localDataStart = lfhOffset + LFH_HEADER_SIZE.toLong() + lfhNameLen.toLong() + lfhExtraLen.toLong()
        if (localDataStart > eocd.directoryOffset ||
            extra.compressedSize > eocd.directoryOffset - localDataStart
        ) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val lfhName = decodeZipEntryBytes(bytes, lfhBase + LFH_HEADER_SIZE, lfhNameLen)
        if (lfhName != headerRawName) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }

        val collisionError = checkPathCollision(
            normalized = effectiveCheck.normalized,
            isDirectory = isDir,
            seenAny = seenAny,
            seenFiles = seenFiles,
            seenDirs = seenDirs,
        )
        if (collisionError != null) {
            return ZipDirectoryCheckResult.Corrupt(collisionError)
        }

        checked += CheckedZipDirectoryEntry(
            headerRawName = headerRawName,
            rawName = effectiveRawName,
            normalizedPath = effectiveCheck.normalized,
            isDirectory = isDir,
            compressedSize = extra.compressedSize,
            uncompressedSize = extra.uncompressedSize,
            localHeaderOffset = lfhOffset,
            localDataEnd = localDataStart + extra.compressedSize,
            encrypted = (flags and 0x0001) != 0,
        )
        offset = nextOffset
    }

    if (records != eocd.expectedCount) {
        return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    if (checked.isEmpty()) {
        if (eocd.directoryOffset != 0L) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
    } else {
        val sortedByOffset = checked.sortedBy { it.localHeaderOffset }
        if (sortedByOffset[0].localHeaderOffset != 0L) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        for (i in 1 until sortedByOffset.size) {
            if (sortedByOffset[i - 1].localDataEnd > sortedByOffset[i].localHeaderOffset) {
                return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
        }
    }

    return ZipDirectoryCheckResult.Valid(checked)
}

private fun findAndValidateEocd(bytes: ByteArray, maxEntries: Int): EocdParseResult {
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

private fun parseEntryExtraFields(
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
                    return ExtraFieldsResult.Corrupt(R.string.files_zip_corrupt_default_reason)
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

private fun readUInt16LE(bytes: ByteArray, offset: Int): Int =
    (bytes[offset].toInt() and 0xFF) or
        ((bytes[offset + 1].toInt() and 0xFF) shl 8)

private fun readUInt32LE(bytes: ByteArray, offset: Int): Long =
    (bytes[offset].toLong() and 0xFFL) or
        ((bytes[offset + 1].toLong() and 0xFFL) shl 8) or
        ((bytes[offset + 2].toLong() and 0xFFL) shl 16) or
        ((bytes[offset + 3].toLong() and 0xFFL) shl 24)

private fun readRawInt64LE(bytes: ByteArray, offset: Int): Long {
    var result = 0L
    for (i in 0 until 8) {
        result = result or ((bytes[offset + i].toLong() and 0xFFL) shl (i * 8))
    }
    return result
}
