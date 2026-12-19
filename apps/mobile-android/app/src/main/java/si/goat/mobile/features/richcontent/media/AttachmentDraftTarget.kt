package si.goat.mobile.features.richcontent.media

import si.goat.mobile.navigation.GoatThreadRef

/**
 * A chat draft that a file from an attachment can join: RN's "Add to chat" in a ZIP entry preview
 * (`ZipArchiveView.tsx:762-768, 813-822`, `addZipEntryToDraft` 623-651). The lane that owns the draft implements
 * it. That is the thread composer (lanes A3 and A8) for a thread attachment and the new-thread draft (lane A9) for a
 * draft attachment. The implementation enforces the draft's own limits as RN's `createComposerFileAttachment` does
 * (the upload size from the machine's capabilities, the number of attachments a message holds).
 */
interface AttachmentDraftTarget {
    /**
     * Adds the file to the draft. Null when it was added, else the message to show under "Could not add file to
     * chat" (RN shows its error text, for example the size limit or "This message already has as many attachments
     * as it can hold.").
     */
    suspend fun addFile(name: String, mimeType: String, bytes: ByteArray): String?
}

/**
 * The draft a thread attachment's "Add to chat" fills: the composer of that thread (RN `scopedThreadKey`,
 * `AttachmentFileScreen.tsx:251-266`). Null when the thread has no draft that takes files (RN: the machine
 * reports no attachment uploads), which hides "Add to chat".
 */
fun interface ThreadAttachmentDraftTargets {
    fun forThread(ref: GoatThreadRef): AttachmentDraftTarget?

    companion object {
        /** No thread draft takes files: "Add to chat" stays hidden until the composer lane supplies its targets. */
        val None = ThreadAttachmentDraftTargets { null }
    }
}
