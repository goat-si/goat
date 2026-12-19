package si.goat.mobile.features.richcontent.media

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Audit N9-103: both attachment routes carry RN's optional name, mimeType and sizeBytes (AttachmentFileScreen.tsx:41-50,
 * MessageAttachments.tsx:131-138), so the header names the file before it loads and after a failed load.
 */
class AttachmentRouteParamsTest {
    private val docxMime = "application/vnd.openxmlformats-officedocument.wordprocessingml.document"

    @Test
    fun aThreadAttachmentLinkReadsNameMimeTypeAndSize() {
        val parsed = GoatDeepLink.parse(
            "goat2://threads/env-1/thr-1/attachments/att-1?name=report.docx&mimeType=${docxMime.replace("/", "%2F")}&sizeBytes=4096",
        )
        assertEquals(
            GoatDeepLink.Route(
                GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-1", "report.docx", docxMime, 4_096L),
            ),
            parsed,
        )
    }

    @Test
    fun aMissingOrInvalidSizeIsNoSize() {
        val bare = GoatDeepLink.parse("goat2://threads/env-1/thr-1/attachments/att-1") as GoatDeepLink.Route
        assertEquals(GoatRoute.ThreadAttachment(GoatThreadRef("env-1", "thr-1"), "att-1"), bare.route)
        val bad = GoatDeepLink.parse("goat2://threads/env-1/thr-1/attachments/att-1?sizeBytes=-3") as GoatDeepLink.Route
        assertNull((bad.route as GoatRoute.ThreadAttachment).sizeBytes)
        val junk = GoatDeepLink.parse("goat2://threads/env-1/thr-1/attachments/att-1?sizeBytes=lots") as GoatDeepLink.Route
        assertNull((junk.route as GoatRoute.ThreadAttachment).sizeBytes)
    }

    @Test
    fun aDraftAttachmentLinkReadsTheSameParams() {
        val parsed = GoatDeepLink.parse("goat2://new/draft/attachments/draft-1?name=notes.txt&mimeType=text%2Fplain&sizeBytes=12")
        val then = (parsed as GoatDeepLink.Draft).then
        assertEquals(GoatRoute.NewTaskAttachment("draft-1", "notes.txt", "text/plain", 12L), then)
    }

    @Test
    fun theHeaderUsesTheLoadedFileThenTheRouteThenTheDefault() {
        assertEquals(
            AttachmentHeader("report.docx", 4_096L),
            resolveAttachmentHeader(null, null, "report.docx", 4_096L, "Attachment"),
        )
        assertEquals(
            AttachmentHeader("final.docx", 5_000L),
            resolveAttachmentHeader("final.docx", 5_000L, "report.docx", 4_096L, "Attachment"),
        )
        assertEquals(AttachmentHeader("report.docx", 5_000L), resolveAttachmentHeader(" ", 5_000L, "report.docx", null, "Attachment"))
        assertEquals(AttachmentHeader("Attachment", 0L), resolveAttachmentHeader(null, null, null, null, "Attachment"))
    }
}
