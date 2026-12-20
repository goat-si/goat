package si.goat.mobile.ui.adaptive

import android.content.ClipData
import android.content.ClipDescription
import android.net.Uri
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.adaptive.AdaptiveDragDropGuard
import si.goat.mobile.features.adaptive.AdaptiveDropCandidate
import si.goat.mobile.features.adaptive.AdaptiveDropPayload
import si.goat.mobile.features.adaptive.AdaptiveDropRejectionReason
import si.goat.mobile.features.adaptive.extractDropCandidatesFromClipData

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
class AdaptiveDragDropTargetTest {

    @Test
    fun ignoresWildcardSingleDescriptionMimeAndInfersConcreteMimeOnValidation() {
        val clip = ClipData(
            ClipDescription("file", arrayOf("*/*")),
            ClipData.Item(Uri.parse("content://com.android.externalstorage.documents/document/spec.pdf")),
        )
        val candidates = extractDropCandidatesFromClipData(clip, contentResolver = null)
        assertEquals(1, candidates.size)
        val uriCandidate = candidates.single() as AdaptiveDropCandidate.UriItem
        assertNull(uriCandidate.mimeType)

        val validated = AdaptiveDragDropGuard.validateCandidates(candidates)
        assertTrue(validated.hasAccepted)
        assertFalse(validated.hasRejected)
        val attachment = validated.accepted.single() as AdaptiveDropPayload.Attachment
        assertEquals("application/pdf", attachment.mimeType)
        assertEquals("spec.pdf", attachment.displayName)
    }

    @Test
    fun extractsConcreteSingleDescriptionMimeAndPlainOrHtmlTextItems() {
        val imageClip = ClipData(
            ClipDescription("image", arrayOf("image/png")),
            ClipData.Item(Uri.parse("content://provider/media/photo.png")),
        )
        val imageCandidates = extractDropCandidatesFromClipData(imageClip, contentResolver = null)
        val imageItem = imageCandidates.single() as AdaptiveDropCandidate.UriItem
        assertEquals("image/png", imageItem.mimeType)

        val textClip = ClipData.newPlainText("snippet", "Hello from split pane")
        val textCandidates = extractDropCandidatesFromClipData(textClip, contentResolver = null)
        val textItem = textCandidates.single() as AdaptiveDropCandidate.TextItem
        assertEquals("Hello from split pane", textItem.text)
        assertEquals("text/plain", textItem.mimeType)

        val htmlClip = ClipData.newHtmlText("html", "", "<b>bold</b>")
        val htmlCandidates = extractDropCandidatesFromClipData(htmlClip, contentResolver = null)
        val htmlItem = htmlCandidates.single() as AdaptiveDropCandidate.TextItem
        assertEquals("<b>bold</b>", htmlItem.text)
        assertEquals("text/html", htmlItem.mimeType)
    }

    @Test
    fun rejectsNonContentSchemesWithoutCrashingAndPreservesRejectionReason() {
        val clip = ClipData(
            ClipDescription("evil", arrayOf("image/png")),
            ClipData.Item(Uri.parse("file:///data/local/tmp/secret.png")),
        )
        val candidates = extractDropCandidatesFromClipData(clip, contentResolver = null)
        val result = AdaptiveDragDropGuard.validateCandidates(candidates)
        assertFalse(result.hasAccepted)
        assertEquals(AdaptiveDropRejectionReason.UNSUPPORTED_URI_SCHEME, result.rejected.single().reason)
    }
}
