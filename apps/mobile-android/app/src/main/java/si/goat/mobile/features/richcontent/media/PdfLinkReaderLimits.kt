package si.goat.mobile.features.richcontent.media

/* Size and work caps of the PDF link reader (PdfLinkAnnotationReader.kt, PdfByteParser.kt) for hostile input. */

/** Maximum PDF payload size scanned for fallback link annotations below API 35 (20 MiB). */
internal const val PDF_LINK_SCAN_MAX_BYTES: Int = 20 * 1024 * 1024

/** Maximum total indirect objects indexed across classic objects and `/ObjStm` streams. */
internal const val PDF_LINK_MAX_OBJECTS: Int = 20_000

/** Maximum `/Type /ObjStm` streams decoded per document. */
internal const val PDF_LINK_MAX_OBJECT_STREAMS: Int = 256

/** Maximum compressed byte length accepted for a single `/ObjStm` stream (2 MiB). */
internal const val PDF_LINK_MAX_STREAM_COMPRESSED_BYTES: Int = 2 * 1024 * 1024

/** Maximum inflated byte length accepted for a single `/ObjStm` stream (2 MiB). */
internal const val PDF_LINK_MAX_STREAM_INFLATED_BYTES: Int = 2 * 1024 * 1024

/** Maximum total inflated bytes decoded across all `/ObjStm` streams in a document (8 MiB). */
internal const val PDF_LINK_MAX_TOTAL_INFLATED_BYTES: Int = 8 * 1024 * 1024

/** Maximum recursion depth for PDF values, indirect reference resolution, and page-tree walks. */
internal const val PDF_LINK_MAX_DEPTH: Int = 32

/** Maximum pages visited in a PDF page tree. */
internal const val PDF_LINK_MAX_PAGES: Int = 2_000

/** Maximum link annotations emitted per page. */
internal const val PDF_LINK_MAX_LINKS_PER_PAGE: Int = 500

/** Maximum decoded byte length of a single PDF string, name, or atom token (16 KiB). */
internal const val PDF_LINK_MAX_TOKEN_BYTES: Int = 16 * 1024

/** Maximum entries parsed from a single PDF array or dictionary. */
internal const val PDF_LINK_MAX_COLLECTION_ITEMS: Int = 4_096
