package si.goat.mobile.features.adaptive

import android.content.ClipData
import android.content.Context
import si.goat.mobile.designsystem.components.setClip
import java.net.URLEncoder
import si.goat.mobile.navigation.GoatThreadRef

/*
 * What Ctrl+Shift+C and the palette's "Copy PR link or thread" copy for an open thread: the thread's pull request
 * link when it has one, else its composer-context chip (RN resolveThreadReferenceCopyTarget and threadChipCopyTarget,
 * packages/client-runtime/src/threadReference.ts:23-74, with packages/shared/src/composerContextReferences.ts).
 */

/** RN ThreadReferenceCopyTarget: a pull request link (plain text) or a thread chip with its context fragment. */
sealed interface ThreadCopyTarget {
    /** What the copy toast shows under its title (RN copyTarget.value). */
    val value: String

    data class PullRequestLink(val url: String) : ThreadCopyTarget {
        override val value: String get() = url
    }

    /** [text] is the chip markdown; [html] carries the fragment the way RN's Android composer writes it. */
    data class ThreadChip(val text: String, val html: String) : ThreadCopyTarget {
        override val value: String get() = text
    }
}

/** RN HardwareKeyboardCommandProvider.tsx:98-110 and 175-199: the PR link first, else the thread chip. */
fun resolveThreadCopyTarget(ref: GoatThreadRef, title: String, pullRequestUrl: String?): ThreadCopyTarget {
    val url = pullRequestUrl?.takeIf { it.isNotBlank() }
    if (url != null) return ThreadCopyTarget.PullRequestLink(url)
    return ThreadCopyTarget.ThreadChip(threadChipReference(ref, title), threadChipClipHtml(ref, title))
}

private const val CONTEXT_HREF_PREFIX = "goat-context://v1/"
private const val LABEL_MAX_CHARS = 200
private val CONTEXT_ID = Regex("^[a-z0-9_-]{1,128}$", RegexOption.IGNORE_CASE)
private val LABEL_BREAKS = Regex("[\\[\\]\\\\\r\n]")
// JavaScript's \s: ASCII and Unicode spaces, line and paragraph separators, and the byte order mark.
private val JS_SPACES = Regex("[\\s\\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000\\uFEFF]+")

/** The thread's composer-context chip, e.g. "[Fix the build](goat-context://v1/thread/thread_abc)". */
fun threadChipReference(ref: GoatThreadRef, title: String): String {
    val label = composerContextLabel(title, kind = "thread")
    val contextId = composerContextId("thread_" + ref.threadId)
    return "[" + label + "](" + CONTEXT_HREF_PREFIX + "thread/" + contextId + ")"
}

/** RN sanitizeComposerContextLabel: no brackets, backslashes or line breaks, one space between words, 200 UTF-16 units. */
internal fun composerContextLabel(label: String, kind: String): String {
    val normalized = label.replace(LABEL_BREAKS, " ").replace(JS_SPACES, " ").trim()
    var end = minOf(LABEL_MAX_CHARS, normalized.length)
    if (end == LABEL_MAX_CHARS && end < normalized.length &&
        normalized[end - 1].isHighSurrogate() && normalized[end].isLowSurrogate()
    ) {
        end -= 1
    }
    val cleaned = normalized.substring(0, end)
    return cleaned.ifEmpty { kind }
}

/** RN toComposerContextId: an id outside [a-z0-9_-]{1,128} becomes a 48-character slug and its FNV-1a hash. */
internal fun composerContextId(producerId: String): String {
    if (CONTEXT_ID.matches(producerId)) return producerId
    val slug = producerId.replace(Regex("[^a-z0-9_-]+", RegexOption.IGNORE_CASE), "-").trim('-').take(48)
    return slug.ifEmpty { "ctx" } + "-" + fnv1a64(producerId)
}

/** RN fnv1a64: two 32-bit FNV-1a passes over the UTF-16 units, forwards and backwards, as 16 hex digits. */
internal fun fnv1a64(value: String): String {
    var forward = 0x811c9dc5.toInt()
    var reverse = 0x9dc5811c.toInt()
    for (index in value.indices) {
        forward = (forward xor value[index].code) * 0x01000193
        reverse = (reverse xor value[value.length - 1 - index].code) * 0x01000193
    }
    return Integer.toHexString(forward).padStart(8, '0') + Integer.toHexString(reverse).padStart(8, '0')
}

/**
 * RN's clipboard fragment for the chip (threadChipCopyTarget.fragment): version 1, the source machine and one thread
 * record, in RN's key order.
 */
fun threadChipFragment(ref: GoatThreadRef, title: String): String {
    val label = composerContextLabel(title, kind = "thread")
    val record = "{" + listOf(
        "\"version\":1",
        "\"kind\":\"thread\"",
        "\"contextId\":" + jsonString(composerContextId("thread_" + ref.threadId)),
        "\"label\":" + jsonString(label),
        "\"title\":" + jsonString(label),
        "\"environmentId\":" + jsonString(ref.environmentId),
        "\"threadId\":" + jsonString(ref.threadId),
    ).joinToString(",") + "}"
    return "{\"version\":1,\"source\":{\"environmentId\":" + jsonString(ref.environmentId) + "},\"records\":[" + record + "]}"
}

/**
 * The HTML clip RN's Android composer writes (GoatComposerClipboard.write, native/android/libs/goat-composer-editor-core):
 * the chip text in a pre element whose data-goat-context-fragment attribute holds the URL-encoded fragment, so a GOAT
 * composer that pastes it keeps the thread as context.
 */
fun threadChipClipHtml(ref: GoatThreadRef, title: String): String {
    val text = threadChipReference(ref, title)
    val encoded = URLEncoder.encode(threadChipFragment(ref, title), "UTF-8").replace("+", "%20")
    val escaped = text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    return "<pre data-goat-context-fragment=\"" + encoded + "\">" + escaped + "</pre>"
}

/** A JSON string literal, escaped as Android's org.json does (including the forward slash). */
private fun jsonString(value: String): String = buildString {
    append('"')
    for (c in value) {
        when (c) {
            '"' -> append("\\\"")
            '\\' -> append("\\\\")
            '/' -> append("\\/")
            '\n' -> append("\\n")
            '\r' -> append("\\r")
            '\t' -> append("\\t")
            '\b' -> append("\\b")
            '\u000C' -> append("\\f")
            else -> if (c < ' ' || c in '\u2028'..'\u2029') append("\\u" + c.code.toString(16).padStart(4, '0')) else append(c)
        }
    }
    append('"')
}

/**
 * Writes [target] the way RN copyThreadReference does on Android (apps/mobile/src/lib/copyThreadReference.ts and
 * GoatComposerClipboard.write in native/android/libs/goat-composer-editor-core): a pull request link as plain text,
 * a thread chip as HTML text whose fragment a GOAT composer imports on paste. False when the clipboard refuses.
 */
internal fun writeThreadCopyTarget(context: Context, target: ThreadCopyTarget): Boolean = context.setClip(
        when (target) {
            is ThreadCopyTarget.PullRequestLink -> ClipData.newPlainText("GOAT", target.url)
            is ThreadCopyTarget.ThreadChip -> ClipData.newHtmlText("GOAT", target.text, target.html)
        },
        notify = false,
    )
