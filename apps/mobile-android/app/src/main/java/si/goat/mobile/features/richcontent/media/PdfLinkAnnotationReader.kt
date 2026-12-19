package si.goat.mobile.features.richcontent.media

private const val PDF_HEADER_SEARCH_WINDOW: Int = 1024
private val PDF_HEADER_MAGIC = "%PDF-".toByteArray(Charsets.ISO_8859_1)

private data class IndexedPdfObj(
    val seq: Int,
    val value: PdfObj,
)

private data class RawObjectStream(
    val seq: Int,
    val dict: PdfObj.Dict,
    val dataStart: Int,
    val dataEnd: Int,
)

private data class PdfBox(
    val x0: Float,
    val y0: Float,
    val x1: Float,
    val y1: Float,
) {
    val width: Float get() = x1 - x0
    val height: Float get() = y1 - y0
}

/**
 * Defensive pure-Kotlin PDF link-annotation reader for Android API < 35 (where
 * `PdfRenderer.Page.getLinkContents()` does not exist).
 *
 * Extracts `/Subtype /Link` annotations whose `/A` action has `/S /URI` and a string `/URI` plus
 * `/Rect`, mapped to 0-based page indices in `/Pages` tree order, across both classic indirect
 * objects and `/Type /ObjStm` object streams with `/FlateDecode`.
 *
 * Hostile-input guarantees:
 * - Refuses encrypted PDFs (`/Encrypt` in any trailer or `/Type /XRef` dictionary) -> empty map.
 * - Ignores non-URI actions (`/JavaScript`, `/Launch`, `/GoTo`, etc.) and non-Link annotations.
 * - Strictly enforces input size, object count, stream compressed/inflated byte budgets, recursion
 *   depth, page count, and per-page link count caps.
 * - Never throws: any parse or decompression error returns `emptyMap()`.
 *
 * [scanPdfPageLinks] also says whether the scan covered the whole document, so the preview can tell the
 * person when links may be missing.
 */
internal fun extractPdfPageLinks(
    bytes: ByteArray,
    maxScanBytes: Int = PDF_LINK_SCAN_MAX_BYTES,
    budget: PdfParseBudget = PdfParseBudget(),
): Map<Int, List<PdfPageLink>> = scanPdfPageLinks(bytes, maxScanBytes, budget).linksByPage

/**
 * The links found and whether every part of the document was read. [complete] is false for a file over the
 * scan cap, an encrypted file, an object stream with a filter or size the reader does not handle, a document
 * past its parse budget, or one the reader could not follow; a complete scan with no links means none exist.
 */
internal data class PdfLinkScan(
    val linksByPage: Map<Int, List<PdfPageLink>>,
    val complete: Boolean,
)

private val INCOMPLETE_LINK_SCAN = PdfLinkScan(emptyMap(), complete = false)

internal fun scanPdfPageLinks(
    bytes: ByteArray,
    maxScanBytes: Int = PDF_LINK_SCAN_MAX_BYTES,
    budget: PdfParseBudget = PdfParseBudget(),
): PdfLinkScan = runCatching { extractPdfPageLinksOrThrow(bytes, maxScanBytes, budget) }.getOrDefault(INCOMPLETE_LINK_SCAN)

private fun extractPdfPageLinksOrThrow(
    bytes: ByteArray,
    maxScanBytes: Int,
    budget: PdfParseBudget,
): PdfLinkScan {
    if (bytes.isEmpty() || bytes.size > maxScanBytes) return INCOMPLETE_LINK_SCAN
    val headerOffset = findMagicOffset(bytes, PDF_HEADER_MAGIC, 0, minOf(bytes.size, PDF_HEADER_SEARCH_WINDOW))
    if (headerOffset < 0) return INCOMPLETE_LINK_SCAN

    val objects = HashMap<Int, IndexedPdfObj>()
    val rawObjStreams = ArrayList<RawObjectStream>()
    var rootRef: PdfObj.Ref? = null
    var nextSeq = 1
    // False once any cap cuts the document short or a page node cannot be followed: links may be missing.
    var complete = true
    val indirectlyTyped = ArrayList<PdfObj.Dict>()
    val streamCandidates = ArrayList<RawObjectStream>()

    val cursor = PdfByteCursor(bytes, pos = headerOffset, budget = budget)
    while (cursor.pos < bytes.size) {
        cursor.skipWhitespaceAndComments()
        if (cursor.pos >= bytes.size) break
        val stepStart = cursor.pos

        if (cursor.matchesKeyword("trailer")) {
            cursor.pos += "trailer".length
            val trailerDict = cursor.readValue(depth = 0) as? PdfObj.Dict
            if (trailerDict != null) {
                if (hasNonNullEntry(trailerDict, "Encrypt")) return INCOMPLETE_LINK_SCAN
                (trailerDict["Root"] as? PdfObj.Ref)?.let { rootRef = it }
            } else {
                complete = false
            }
            continue
        }

        val header = cursor.tryReadIndirectObjectHeader()
        if (header != null) {
            val (objNum, _) = header
            val objValue = cursor.readValue(depth = 0)
            val dict = objValue as? PdfObj.Dict
            if (objValue == null) complete = false
            // A /Type given by reference is resolved once every object is indexed.
            if (dict != null && dict["Type"] is PdfObj.Ref) indirectlyTyped.add(dict)
            if (dict != null && dict.name("Type") == "XRef") {
                if (hasNonNullEntry(dict, "Encrypt")) return INCOMPLETE_LINK_SCAN
                (dict["Root"] as? PdfObj.Ref)?.let { rootRef = it }
            }

            cursor.skipWhitespaceAndComments()
            if (cursor.matchesKeyword("stream")) {
                val body = consumeStreamBody(cursor, bytes, dict)
                if (!body.terminated) complete = false
                if (dict != null && (dict.name("Type") == "ObjStm" || dict["Type"] is PdfObj.Ref)) {
                    streamCandidates.add(RawObjectStream(seq = nextSeq++, dict = dict, dataStart = body.start, dataEnd = body.end))
                }
            }

            if (objValue != null) {
                val existing = objects[objNum]
                if (existing != null || objects.size < PDF_LINK_MAX_OBJECTS) {
                    objects[objNum] = IndexedPdfObj(seq = nextSeq++, value = objValue)
                } else {
                    complete = false
                }
            }

            cursor.skipWhitespaceAndComments()
            if (cursor.matchesKeyword("endobj")) {
                cursor.pos += "endobj".length
            }
            continue
        }

        cursor.skipToken()
        if (cursor.pos <= stepStart) cursor.pos = stepStart + 1
    }

    for (dict in indirectlyTyped) {
        if (resolveName(dict["Type"], objects) == "XRef") {
            if (hasNonNullEntry(dict, "Encrypt")) return INCOMPLETE_LINK_SCAN
            if (rootRef == null) rootRef = dict["Root"] as? PdfObj.Ref
        }
    }
    for (candidate in streamCandidates) {
        if (resolveName(candidate.dict["Type"], objects) != "ObjStm") continue
        if (rawObjStreams.size >= PDF_LINK_MAX_OBJECT_STREAMS) complete = false else rawObjStreams.add(candidate)
    }

    val streamsComplete = decodeObjectStreams(bytes, rawObjStreams, objects, budget)

    val catalog = findCatalogDict(rootRef, objects) ?: return INCOMPLETE_LINK_SCAN
    val pagesRoot = catalog["Pages"] ?: return INCOMPLETE_LINK_SCAN

    val linksByPage = LinkedHashMap<Int, List<PdfPageLink>>()
    val visitedNodes = HashSet<Int>()
    var nextPageIndex = 0

    fun walkPageTree(
        nodeObj: PdfObj,
        inheritedMediaBox: PdfBox?,
        inheritedCropBox: PdfBox?,
        inheritedRotate: Int,
        depth: Int,
    ) {
        if (depth > PDF_LINK_MAX_DEPTH || nextPageIndex >= PDF_LINK_MAX_PAGES) {
            complete = false
            return
        }
        val refId = (nodeObj as? PdfObj.Ref)?.objNum
        if (refId != null && !visitedNodes.add(refId)) {
            complete = false
            return
        }

        val dict = resolveObj(nodeObj, objects) as? PdfObj.Dict
        if (dict == null) {
            complete = false
            return
        }
        val mediaBox = parsePdfBox(dict["MediaBox"], objects) ?: inheritedMediaBox
        val cropBox = parsePdfBox(dict["CropBox"], objects) ?: inheritedCropBox
        val rotate = (resolveObj(dict["Rotate"], objects)?.asLongOrNull()?.toInt()) ?: inheritedRotate

        val typeName = resolveName(dict["Type"], objects)
        val kids = resolveObj(dict["Kids"], objects) as? PdfObj.Array
        if (typeName == "Pages" || (typeName != "Page" && kids != null)) {
            // A page-tree node whose kids cannot be read hides its pages.
            if (kids == null) complete = false
            for (kid in kids?.items.orEmpty()) {
                if (nextPageIndex >= PDF_LINK_MAX_PAGES) {
                    complete = false
                    break
                }
                walkPageTree(kid, mediaBox, cropBox, rotate, depth + 1)
            }
            return
        }

        if (typeName != "Page") {
            complete = false
            return
        }
        val pageIndex = nextPageIndex++
        val effectiveBox = effectivePageBox(mediaBox, cropBox)
        val pageLinks = extractLinksFromPageDict(dict, effectiveBox, rotate, objects) { complete = false }
        if (pageLinks.isNotEmpty()) {
            linksByPage[pageIndex] = pageLinks
        }
    }

    walkPageTree(
        nodeObj = pagesRoot,
        inheritedMediaBox = null,
        inheritedCropBox = null,
        inheritedRotate = 0,
        depth = 0,
    )

    return PdfLinkScan(linksByPage, complete = complete && streamsComplete && !budget.truncated)
}

private fun decodeObjectStreams(
    bytes: ByteArray,
    rawObjStreams: List<RawObjectStream>,
    objects: HashMap<Int, IndexedPdfObj>,
    budget: PdfParseBudget,
): Boolean {
    // False once any object stream is skipped, since its objects may hold links.
    var complete = true
    var totalInflatedBytes = 0
    for (stream in rawObjStreams) {
        val remainingBudget = PDF_LINK_MAX_TOTAL_INFLATED_BYTES - totalInflatedBytes
        if (remainingBudget <= 0) {
            complete = false
            break
        }

        val rawSliceEnd = resolveBoundedStreamEnd(stream, objects)
        val compressedLen = rawSliceEnd - stream.dataStart
        val filterKind = resolveObjStmFilterKind(stream.dict, objects)
        if (compressedLen <= 0 || compressedLen > PDF_LINK_MAX_STREAM_COMPRESSED_BYTES ||
            hasUnsupportedPredictor(stream.dict, objects) || filterKind == null
        ) {
            complete = false
            continue
        }
        val maxOutputBytes = minOf(PDF_LINK_MAX_STREAM_INFLATED_BYTES, remainingBudget)

        val decoded: ByteArray? = when (filterKind) {
            ObjStmFilterKind.NONE ->
                if (compressedLen > maxOutputBytes) null else bytes.copyOfRange(stream.dataStart, rawSliceEnd)
            ObjStmFilterKind.FLATE -> inflateBounded(bytes, stream.dataStart, compressedLen, maxOutputBytes)
        }
        if (decoded == null) {
            complete = false
            continue
        }
        totalInflatedBytes += decoded.size

        val count = resolveObj(stream.dict["N"], objects)?.asLongOrNull()?.toInt()
        val first = resolveObj(stream.dict["First"], objects)?.asLongOrNull()?.toInt()
        if (count == null || first == null || count <= 0 || first < 0 || first > decoded.size) {
            complete = false
            continue
        }

        if (count > PDF_LINK_MAX_OBJECTS) complete = false
        val boundedCount = minOf(count, PDF_LINK_MAX_OBJECTS)
        val headerCursor = PdfByteCursor(decoded, pos = 0, end = first, budget = budget)
        val entries = ArrayList<Pair<Int, Int>>(minOf(boundedCount, 256))
        // Offsets in an object stream increase (ISO 32000-1, 7.5.7); a repeated or smaller one would parse the
        // same bytes again, so it is dropped.
        var lastOffset = -1
        for (i in 0 until boundedCount) {
            val objNum = headerCursor.readIntOrNull()?.toInt()
            val relOffset = headerCursor.readIntOrNull()?.toInt()
            if (objNum == null || relOffset == null) {
                // The header lists fewer entries than /N says: the rest cannot be found.
                complete = false
                break
            }
            if (objNum > 0 && relOffset > lastOffset && first + relOffset < decoded.size) {
                entries.add(objNum to relOffset)
                lastOffset = relOffset
            } else {
                complete = false
            }
        }

        for ((objNum, relOffset) in entries) {
            val existing = objects[objNum]
            if (existing != null && existing.seq > stream.seq) continue
            if (existing == null && objects.size >= PDF_LINK_MAX_OBJECTS) {
                complete = false
                break
            }
            val itemCursor = PdfByteCursor(decoded, pos = first + relOffset, end = decoded.size, budget = budget)
            val parsed = itemCursor.readValue(depth = 0)
            if (parsed == null) {
                complete = false
                continue
            }
            objects[objNum] = IndexedPdfObj(seq = stream.seq, value = parsed)
        }
    }
    return complete
}

private enum class ObjStmFilterKind { NONE, FLATE }

private fun resolveObjStmFilterKind(
    dict: PdfObj.Dict,
    objects: Map<Int, IndexedPdfObj>,
): ObjStmFilterKind? {
    val filter = resolveObj(dict["Filter"], objects) ?: return ObjStmFilterKind.NONE
    return when (filter) {
        is PdfObj.Null -> ObjStmFilterKind.NONE
        is PdfObj.Name -> if (filter.value == "FlateDecode" || filter.value == "Fl") ObjStmFilterKind.FLATE else null
        is PdfObj.Array -> {
            if (filter.items.isEmpty()) return ObjStmFilterKind.NONE
            if (filter.items.size != 1) return null
            val only = resolveName(filter.items[0], objects)
            if (only == "FlateDecode" || only == "Fl") ObjStmFilterKind.FLATE else null
        }
        else -> null
    }
}

private fun hasUnsupportedPredictor(
    dict: PdfObj.Dict,
    objects: Map<Int, IndexedPdfObj>,
): Boolean {
    val parms = resolveObj(dict["DecodeParms"], objects) ?: return false
    val parmDict = when (parms) {
        is PdfObj.Dict -> parms
        is PdfObj.Array -> parms.items.firstOrNull()?.let { resolveObj(it, objects) as? PdfObj.Dict }
        else -> null
    } ?: return false
    val predictor = resolveObj(parmDict["Predictor"], objects)?.asLongOrNull() ?: return false
    return predictor > 1L
}

private fun resolveBoundedStreamEnd(
    stream: RawObjectStream,
    objects: Map<Int, IndexedPdfObj>,
): Int {
    val resolvedLen = resolveObj(stream.dict["Length"], objects)?.asLongOrNull()
    val rawLen = stream.dataEnd - stream.dataStart
    if (resolvedLen != null && resolvedLen in 1L..rawLen.toLong()) {
        return stream.dataStart + resolvedLen.toInt()
    }
    return stream.dataEnd
}

private fun extractLinksFromPageDict(
    pageDict: PdfObj.Dict,
    effectiveBox: PdfBox,
    rotate: Int,
    objects: Map<Int, IndexedPdfObj>,
    onIncomplete: () -> Unit,
): List<PdfPageLink> {
    // Absent annotations and annotations that are not URI links are skipped on purpose; anything present
    // that cannot be read (a dangling reference, a wrong type) may hide a link and makes the scan incomplete.
    val annotsValue = pageDict["Annots"] ?: return emptyList()
    val annots = resolveObj(annotsValue, objects) as? PdfObj.Array
    if (annots == null) {
        onIncomplete()
        return emptyList()
    }
    val result = ArrayList<PdfPageLink>()
    for (entry in annots.items) {
        if (result.size >= PDF_LINK_MAX_LINKS_PER_PAGE) {
            onIncomplete()
            break
        }
        val annot = resolveObj(entry, objects) as? PdfObj.Dict
        if (annot == null) {
            onIncomplete()
            continue
        }
        if (resolveName(annot["Subtype"], objects) != "Link") continue
        val actionValue = annot["A"] ?: continue
        val action = resolveObj(actionValue, objects) as? PdfObj.Dict
        if (action == null) {
            onIncomplete()
            continue
        }
        if (resolveName(action["S"], objects) != "URI") continue
        val uriObj = resolveObj(action["URI"], objects) as? PdfObj.Str
        val rawRect = parsePdfBox(annot["Rect"], objects)
        if (uriObj == null || rawRect == null) {
            onIncomplete()
            continue
        }
        val uri = uriObj.decodeText().trim()
        if (uri.isEmpty()) continue
        val mappedRect = mapPdfRectToTopLeftPagePoints(rawRect, effectiveBox, rotate)
        if (mappedRect == null) {
            onIncomplete()
            continue
        }
        result.add(PdfPageLink(uri = uri, bounds = listOf(mappedRect)))
    }
    return result
}

private fun mapPdfRectToTopLeftPagePoints(
    rect: PdfBox,
    pageBox: PdfBox,
    rotate: Int,
): PdfPageRect? {
    val boxW = pageBox.width
    val boxH = pageBox.height
    if (boxW <= 0f || boxH <= 0f) return null

    val ux0 = rect.x0 - pageBox.x0
    val ux1 = rect.x1 - pageBox.x0
    val uy0 = rect.y0 - pageBox.y0
    val uy1 = rect.y1 - pageBox.y0

    val normalizedRotate = ((rotate % 360) + 360) % 360
    val mapped = when (normalizedRotate) {
        90 -> PdfPageRect(left = uy0, top = ux0, right = uy1, bottom = ux1)
        180 -> PdfPageRect(left = boxW - ux1, top = uy0, right = boxW - ux0, bottom = uy1)
        270 -> PdfPageRect(left = boxH - uy1, top = boxW - ux1, right = boxH - uy0, bottom = boxW - ux0)
        else -> PdfPageRect(left = ux0, top = boxH - uy1, right = ux1, bottom = boxH - uy0)
    }
    if (!mapped.left.isFinite() || !mapped.top.isFinite() || !mapped.right.isFinite() || !mapped.bottom.isFinite()) {
        return null
    }
    if (mapped.right <= mapped.left || mapped.bottom <= mapped.top) return null
    return mapped
}

private fun effectivePageBox(mediaBox: PdfBox?, cropBox: PdfBox?): PdfBox {
    if (cropBox != null && mediaBox != null) {
        val x0 = maxOf(cropBox.x0, mediaBox.x0)
        val y0 = maxOf(cropBox.y0, mediaBox.y0)
        val x1 = minOf(cropBox.x1, mediaBox.x1)
        val y1 = minOf(cropBox.y1, mediaBox.y1)
        if (x1 > x0 && y1 > y0) return PdfBox(x0, y0, x1, y1)
    }
    return cropBox ?: mediaBox ?: PdfBox(0f, 0f, 612f, 792f)
}

private fun parsePdfBox(obj: PdfObj?, objects: Map<Int, IndexedPdfObj>): PdfBox? {
    val arr = resolveObj(obj, objects) as? PdfObj.Array ?: return null
    if (arr.items.size != 4) return null
    val a = resolveObj(arr.items[0], objects)?.asDoubleOrNull()?.toFloat() ?: return null
    val b = resolveObj(arr.items[1], objects)?.asDoubleOrNull()?.toFloat() ?: return null
    val c = resolveObj(arr.items[2], objects)?.asDoubleOrNull()?.toFloat() ?: return null
    val d = resolveObj(arr.items[3], objects)?.asDoubleOrNull()?.toFloat() ?: return null
    if (!a.isFinite() || !b.isFinite() || !c.isFinite() || !d.isFinite()) return null
    val x0 = minOf(a, c)
    val x1 = maxOf(a, c)
    val y0 = minOf(b, d)
    val y1 = maxOf(b, d)
    return if (x1 > x0 && y1 > y0) PdfBox(x0, y0, x1, y1) else null
}

private fun findCatalogDict(
    rootRef: PdfObj.Ref?,
    objects: Map<Int, IndexedPdfObj>,
): PdfObj.Dict? {
    if (rootRef != null) {
        val resolved = resolveObj(rootRef, objects) as? PdfObj.Dict
        if (resolved != null) return resolved
    }
    for (entry in objects.values) {
        val dict = entry.value as? PdfObj.Dict ?: continue
        if (resolveName(dict["Type"], objects) == "Catalog") return dict
    }
    return null
}

private fun resolveObj(
    obj: PdfObj?,
    objects: Map<Int, IndexedPdfObj>,
    depth: Int = 0,
): PdfObj? {
    var current = obj ?: return null
    var hops = depth
    while (current is PdfObj.Ref) {
        if (hops >= PDF_LINK_MAX_DEPTH) return null
        current = objects[current.objNum]?.value ?: return null
        hops++
    }
    return current
}

private fun resolveName(obj: PdfObj?, objects: Map<Int, IndexedPdfObj>): String? =
    (resolveObj(obj, objects) as? PdfObj.Name)?.value

private fun hasNonNullEntry(dict: PdfObj.Dict, key: String): Boolean {
    val value = dict[key] ?: return false
    return value !is PdfObj.Null
}

private fun findMagicOffset(bytes: ByteArray, magic: ByteArray, start: Int, limitEnd: Int): Int {
    val maxStart = minOf(limitEnd, bytes.size) - magic.size
    var i = start
    while (i <= maxStart) {
        var match = true
        for (j in magic.indices) {
            if (bytes[i + j] != magic[j]) {
                match = false
                break
            }
        }
        if (match) return i
        i++
    }
    return -1
}
