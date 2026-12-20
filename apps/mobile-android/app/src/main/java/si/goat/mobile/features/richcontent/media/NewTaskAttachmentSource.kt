package si.goat.mobile.features.richcontent.media

import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload

/**
 * RN `@goat2/client` `COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS` (`packages/goat2-client/src/composerPaste.ts:8`).
 * Pasted-text draft attachments larger than this limit cannot be unwrapped inline into the composer.
 */
const val COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS: Int = 25_000

/**
 * RN `@goat2/client` `COMPOSER_PASTE_MAX_INPUT_CHARS` (`packages/goat2-client/src/composerPaste.ts:9`).
 */
const val COMPOSER_PASTE_MAX_INPUT_CHARS: Int = 120_000

/**
 * Result of unwrapping a pasted-text draft attachment back into the new-task composer
 * (`AttachmentFileScreen.tsx:137-155`).
 */
sealed interface PasteInlineResult {
    /** Unwrapped into the composer and removed from draft attachments; screen navigates back. */
    data object Pasted : PasteInlineResult

    /**
     * Unwrapping would exceed the 120,000-character message limit; [AttachmentFileScreen] alerts
     * `"Cannot paste inline"` / `"Unwrapping this pasted text would exceed the message character limit."`.
     */
    data object ExceedsInputLimit : PasteInlineResult

    /** Draft or attachment was no longer available; stay without alerting. */
    data object Unavailable : PasteInlineResult
}

/**
 * Contract lane A9 implements so [AttachmentFileScreen] can render
 * `GoatRoute.NewTaskAttachment(attachmentId)` (`new/draft/attachments/:attachmentId`,
 * RN `Stack.tsx:879-883`, `AttachmentFileScreen.tsx:62-79, 123-166, 224-233`).
 *
 * Register in A9 via:
 * `registry.registerNewTaskAttachmentDestination(source)`
 */
interface NewTaskAttachmentSource {
    /** Loads the draft attachment's bytes, name and MIME type. */
    suspend fun load(attachmentId: String): HostCallResult<HostMediaPayload>

    /**
     * True when [attachmentId] is a pasted-text draft file attachment
     * (RN: `localAttachment?.type === "file" && localAttachment.source?._tag === "pasted-text"`).
     * [AttachmentFileScreen] additionally checks that the decoded text is non-truncated and
     * satisfies [canUnwrapPastedTextInline] before displaying `"Paste inline"`.
     */
    fun canPasteInline(attachmentId: String): Boolean

    /**
     * Unwraps [text] from [attachmentId] inline into the draft composer text and removes the
     * attachment from the draft (RN `unwrapComposerDraftPastedText`).
     */
    fun pasteInline(attachmentId: String, text: String): PasteInlineResult

    /** Removes [attachmentId] from the draft (RN `removeComposerDraftAttachment`). */
    fun removeFromDraft(attachmentId: String)

    /**
     * Where "Add to chat" in a ZIP entry of a draft attachment puts the entry: the same new-thread draft (RN
     * `draftKey`, AttachmentFileScreen.tsx:266). Null hides "Add to chat"; the default keeps it hidden.
     */
    val draftTarget: AttachmentDraftTarget? get() = null
}

/**
 * RN `canUnwrapPastedTextInline` (`packages/goat2-client/src/composerPaste.ts:323-333`).
 */
fun canUnwrapPastedTextInline(
    text: String,
    currentDraftChars: Int = 0,
    maxInputChars: Int = COMPOSER_PASTE_MAX_INPUT_CHARS,
    maxUnwrapChars: Int = COMPOSER_PASTE_INLINE_UNWRAP_MAX_CHARS,
): Boolean {
    val chars = text.length
    val separatorOverhead = if (currentDraftChars > 0) 2 else 0
    return chars <= maxUnwrapChars && currentDraftChars + separatorOverhead + chars <= maxInputChars
}

/**
 * True when `"Paste inline"` should appear in [AttachmentFileScreen]'s overflow menu
 * (`AttachmentFileScreen.tsx:130-136`).
 */
internal fun shouldShowPasteInlineAction(
    isDraft: Boolean,
    sourceSupportsPasteInline: Boolean,
    textPreview: DecodedTextPreview?,
): Boolean = isDraft &&
    sourceSupportsPasteInline &&
    textPreview != null &&
    !textPreview.truncated &&
    canUnwrapPastedTextInline(textPreview.text)

/** Ordered menu action IDs for [AttachmentFileScreen]'s `"File actions"` overflow menu (`AttachmentFileScreen.tsx:157-234`). */
internal enum class AttachmentMenuActionId {
    PASTE_INLINE,
    PREVIEW,
    SOURCE,
    WORD_WRAP,
    COPY,
    SHARE,
    OPEN_IN_VIEWER,
    REMOVE_FROM_DRAFT,
}

internal fun resolveAttachmentMenuActions(
    isDraft: Boolean,
    canPasteInline: Boolean,
    renderedMode: AttachmentRenderedMode?,
    activeMode: AttachmentActiveMode,
    hasTextContent: Boolean,
    canOpenInViewer: Boolean,
): List<AttachmentMenuActionId> = buildList {
    if (canPasteInline) add(AttachmentMenuActionId.PASTE_INLINE)
    if (renderedMode != null) {
        add(AttachmentMenuActionId.PREVIEW)
        add(AttachmentMenuActionId.SOURCE)
    }
    if (hasTextContent && activeMode == AttachmentActiveMode.SOURCE) {
        add(AttachmentMenuActionId.WORD_WRAP)
    }
    if (hasTextContent) {
        add(AttachmentMenuActionId.COPY)
    }
    add(AttachmentMenuActionId.SHARE)
    if (canOpenInViewer) {
        add(AttachmentMenuActionId.OPEN_IN_VIEWER)
    }
    if (isDraft) {
        add(AttachmentMenuActionId.REMOVE_FROM_DRAFT)
    }
}
