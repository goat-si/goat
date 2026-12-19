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

private const val CD_ENTRY_SIGNATURE: Long = 0x02014b50L
private const val LFH_SIGNATURE: Long = 0x04034b50L

private const val CD_HEADER_SIZE = 46
private const val LFH_HEADER_SIZE = 30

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
    val compressionMethod: Int,
    val crc32: Long,
    val localCrc32: Long,
    val compressedSize: Long,
    val uncompressedSize: Long,
    val localHeaderOffset: Long,
    val localDataStart: Long,
    val localDataEnd: Long,
    val hasDataDescriptor: Boolean,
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

/**
 * Decodes raw ZIP entry name bytes per entry: strict UTF-8 when general-purpose bit 11 (EFS)
 * is set (returning null on malformed UTF-8), otherwise UTF-8 falling back to CP437
 * (`zipArchiveSafety.ts:100-108`, `boundedZip.ts:17-27`).
 */
internal fun decodeZipEntryName(
    bytes: ByteArray,
    offset: Int = 0,
    length: Int = bytes.size - offset,
    utf8Flag: Boolean,
): String? = if (utf8Flag) {
    decodeUtf8Strict(bytes, offset, length)
} else {
    decodeZipEntryBytes(bytes, offset, length)
}

private data class PendingCheckedEntry(
    val index: Int,
    val entry: CheckedZipDirectoryEntry,
)

/**
 * Validates a ZIP archive's EOCD (bounded backward search), ZIP64 directory (single-disk standard
 * records matching RN `zipDirectory.ts`), central-directory bounds, counts, extra fields
 * (`0x0001` ZIP64 and `0x7075` Info-ZIP Unicode Path), Unix symlink/special modes, path safety and
 * collisions, STORE/zero-compressed/ratio anomalies, per-entry UTF-8/CP437 names, local-header
 * offsets/spans, and central-vs-local/data-descriptor CRC-32 integrity BEFORE inflating any
 * payload.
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
    val pending = ArrayList<PendingCheckedEntry>(minOf(eocd.expectedCount, maxEntries))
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
        val cdCrc32 = readUInt32LE(bytes, base + 16)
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

        val headerRawName = decodeZipEntryName(
            bytes = bytes,
            offset = nameStart,
            length = nameLength,
            utf8Flag = (flags and ZIP_FLAG_UTF8) != 0,
        ) ?: return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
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
        if (method == ZIP_METHOD_STORED && extra.compressedSize != extra.uncompressedSize) {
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
        // Subtract instead of adding: a ZIP64 offset near Long.MAX_VALUE would overflow lfhOffset + size.
        if (lfhOffset < 0L || eocd.directoryOffset < LFH_HEADER_SIZE ||
            lfhOffset > eocd.directoryOffset - LFH_HEADER_SIZE
        ) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val lfhBase = lfhOffset.toInt()
        if (readUInt32LE(bytes, lfhBase) != LFH_SIGNATURE) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val lfhFlags = readUInt16LE(bytes, lfhBase + 6)
        if (readUInt16LE(bytes, lfhBase + 8) != method) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val lfhCrc32 = readUInt32LE(bytes, lfhBase + 14)
        val rawLfhCompressed = readUInt32LE(bytes, lfhBase + 18)
        val rawLfhUncompressed = readUInt32LE(bytes, lfhBase + 22)
        val lfhNameLen = readUInt16LE(bytes, lfhBase + 26)
        val lfhExtraLen = readUInt16LE(bytes, lfhBase + 28)
        val lfhNameStart = lfhBase + LFH_HEADER_SIZE
        val lfhExtraStart = lfhNameStart + lfhNameLen
        val localDataStart = lfhOffset + LFH_HEADER_SIZE.toLong() + lfhNameLen.toLong() + lfhExtraLen.toLong()
        if (localDataStart > eocd.directoryOffset ||
            extra.compressedSize > eocd.directoryOffset - localDataStart
        ) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val lfhName = decodeZipEntryName(
            bytes = bytes,
            offset = lfhNameStart,
            length = lfhNameLen,
            utf8Flag = (lfhFlags and ZIP_FLAG_UTF8) != 0,
        ) ?: return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        if (lfhName != headerRawName) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }

        val localExtra = when (
            val parsedLocalExtra = parseLocalExtraFields(
                bytes = bytes,
                extraOffset = lfhExtraStart,
                extraLength = lfhExtraLen,
                rawCompressed = rawLfhCompressed,
                rawUncompressed = rawLfhUncompressed,
            )
        ) {
            is LocalExtraResult.Valid -> parsedLocalExtra
            is LocalExtraResult.Corrupt -> return ZipDirectoryCheckResult.Corrupt(parsedLocalExtra.reasonRes)
        }

        val hasDataDescriptor = (lfhFlags and ZIP_FLAG_DATA_DESCRIPTOR) != 0
        if (hasDataDescriptor) {
            if ((lfhCrc32 != 0L && lfhCrc32 != cdCrc32) ||
                (localExtra.compressedSize != 0L && localExtra.compressedSize != extra.compressedSize) ||
                (localExtra.uncompressedSize != 0L && localExtra.uncompressedSize != extra.uncompressedSize)
            ) {
                return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
        } else {
            if (lfhCrc32 != cdCrc32 ||
                localExtra.compressedSize != extra.compressedSize ||
                localExtra.uncompressedSize != extra.uncompressedSize
            ) {
                return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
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

        pending += PendingCheckedEntry(
            index = pending.size,
            entry = CheckedZipDirectoryEntry(
                headerRawName = headerRawName,
                rawName = effectiveRawName,
                normalizedPath = effectiveCheck.normalized,
                isDirectory = isDir,
                compressionMethod = method,
                crc32 = cdCrc32,
                localCrc32 = lfhCrc32,
                compressedSize = extra.compressedSize,
                uncompressedSize = extra.uncompressedSize,
                localHeaderOffset = lfhOffset,
                localDataStart = localDataStart,
                localDataEnd = localDataStart + extra.compressedSize,
                hasDataDescriptor = hasDataDescriptor,
                encrypted = (flags and ZIP_FLAG_ENCRYPTED) != 0 || (lfhFlags and ZIP_FLAG_ENCRYPTED) != 0,
            ),
        )
        offset = nextOffset
    }

    if (records != eocd.expectedCount) {
        return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }

    if (pending.isEmpty()) {
        if (eocd.directoryOffset != 0L) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        return ZipDirectoryCheckResult.Valid(emptyList())
    }

    val resolved = ArrayList<CheckedZipDirectoryEntry>(pending.map { it.entry })
    val sortedByOffset = pending.sortedBy { it.entry.localHeaderOffset }
    if (sortedByOffset[0].entry.localHeaderOffset != 0L) {
        return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
    }
    for (i in sortedByOffset.indices) {
        val current = sortedByOffset[i]
        val entry = current.entry
        val nextBoundary = if (i + 1 < sortedByOffset.size) {
            sortedByOffset[i + 1].entry.localHeaderOffset
        } else {
            eocd.directoryOffset
        }
        if (entry.localDataEnd > nextBoundary) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
        val gap = nextBoundary - entry.localDataEnd
        if (entry.hasDataDescriptor) {
            val descriptor = parseDataDescriptor(
                bytes = bytes,
                descriptorOffset = entry.localDataEnd,
                availableBytes = gap,
                expectedCompressedSize = entry.compressedSize,
                expectedUncompressedSize = entry.uncompressedSize,
            ) ?: return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            if (descriptor.crc32 != entry.crc32 || entry.localDataEnd + descriptor.byteLength != nextBoundary) {
                return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
            }
            resolved[current.index] = entry.copy(localCrc32 = descriptor.crc32)
        } else if (gap != 0L) {
            return ZipDirectoryCheckResult.Corrupt(R.string.files_zip_corrupt_default_reason)
        }
    }

    return ZipDirectoryCheckResult.Valid(resolved)
}
