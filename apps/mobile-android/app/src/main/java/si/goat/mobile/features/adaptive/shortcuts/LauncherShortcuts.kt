package si.goat.mobile.features.adaptive.shortcuts

/**
 * Maximum number of recent threads published as dynamic launcher shortcuts
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:7`).
 */
const val MAX_RECENT_THREAD_SHORTCUTS = 3

/**
 * Dynamic shortcut id for the "New task" launcher action
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:9`).
 */
const val NEW_TASK_SHORTCUT_ID = "new-task"

/**
 * Deep-link path opened by the "New task" launcher action
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:10`, `apps/mobile/src/Stack.tsx:827`).
 */
const val NEW_TASK_SHORTCUT_HREF = "/new"

/**
 * Label of the "New task" launcher action
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:107`).
 */
const val NEW_TASK_SHORTCUT_TITLE = "New task"

/**
 * Fallback shortcut label when a recent thread has no non-blank title
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:57-60`).
 */
const val THREAD_SHORTCUT_FALLBACK_TITLE = "Thread"

/**
 * Allowlist pattern for thread launcher shortcut hrefs
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:14`).
 */
private val THREAD_SHORTCUT_HREF_REGEX = Regex("^/threads/[^/?#]+/[^/?#]+$")

private val HEX_DIGITS = "0123456789ABCDEF".toCharArray()

/**
 * Persisted record of a recently opened thread used to build dynamic launcher shortcuts
 * (`apps/mobile/src/persistence/mobile-storage.ts:62-66`).
 */
data class RecentThreadShortcut(
    val environmentId: String,
    val threadId: String,
    val title: String,
)

/**
 * A single dynamic Android launcher shortcut ready to publish
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:103-119`).
 */
data class LauncherShortcutAction(
    val id: String,
    val title: String,
    val href: String,
)

/**
 * Builds the deep-link path for a recent thread shortcut using JavaScript `encodeURIComponent`
 * semantics so encoded segments never split or collide
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:16-18`).
 */
fun threadShortcutHref(thread: RecentThreadShortcut): String =
    "/threads/${encodeUriComponent(thread.environmentId)}/${encodeUriComponent(thread.threadId)}"

/**
 * Returns the trimmed thread title or [THREAD_SHORTCUT_FALLBACK_TITLE] when blank
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:57-60`).
 */
fun threadShortcutLabel(thread: RecentThreadShortcut): String {
    val title = thread.title.trim()
    return title.ifEmpty { THREAD_SHORTCUT_FALLBACK_TITLE }
}

/**
 * Allowlists shortcut destinations so malformed or stale launcher shortcuts cannot navigate to
 * unintended routes (`apps/mobile/src/features/shortcuts/appShortcuts.ts:62-70`).
 */
fun shortcutHref(raw: String?): String? {
    if (raw == null) return null
    return if (raw == NEW_TASK_SHORTCUT_HREF || THREAD_SHORTCUT_HREF_REGEX.matches(raw)) {
        raw
    } else {
        null
    }
}

/**
 * Moves [opened] to the front of [current] without duplicating it, preserving an existing
 * non-blank title when [opened] carries a blank one, and caps the result at
 * [MAX_RECENT_THREAD_SHORTCUTS] (`apps/mobile/src/features/shortcuts/appShortcuts.ts:72-89`).
 */
fun withRecentThreadShortcut(
    current: List<RecentThreadShortcut>,
    opened: RecentThreadShortcut,
): List<RecentThreadShortcut> {
    val existing = current.firstOrNull { thread ->
        thread.environmentId == opened.environmentId && thread.threadId == opened.threadId
    }
    val title = if (opened.title.trim().isNotEmpty()) {
        opened.title
    } else {
        existing?.title ?: opened.title
    }
    if (existing != null && current.firstOrNull() === existing && existing.title == title) {
        return current
    }

    return buildList {
        add(
            RecentThreadShortcut(
                environmentId = opened.environmentId,
                threadId = opened.threadId,
                title = title,
            ),
        )
        for (thread in current) {
            if (thread !== existing) {
                add(thread)
            }
        }
    }.take(MAX_RECENT_THREAD_SHORTCUTS)
}

/**
 * Drops stored shortcuts whose environment is no longer in [knownEnvironments], and records
 * [opened] only when its environment is known
 * (`apps/mobile/src/features/shortcuts/appShortcuts.ts:91-101`).
 */
fun reconcileRecentThreadShortcuts(
    current: List<RecentThreadShortcut>,
    opened: RecentThreadShortcut?,
    knownEnvironments: Set<String>,
): List<RecentThreadShortcut> {
    val kept = current.filter { thread -> thread.environmentId in knownEnvironments }
    val retained = if (kept.size == current.size) current else kept
    return if (opened != null && opened.environmentId in knownEnvironments) {
        withRecentThreadShortcut(retained, opened)
    } else {
        retained
    }
}

/**
 * Builds the ordered list of launcher shortcut actions (`New task` first, then up to
 * [MAX_RECENT_THREAD_SHORTCUTS] recent threads), omitting actions whose destination screen is not
 * registered in the native navigator (`apps/mobile/src/features/shortcuts/appShortcuts.ts:103-119`).
 */
fun buildShortcutActions(
    recents: List<RecentThreadShortcut>,
    includeNewTask: Boolean = true,
    includeThreads: Boolean = true,
): List<LauncherShortcutAction> = buildList {
    if (includeNewTask) {
        add(
            LauncherShortcutAction(
                id = NEW_TASK_SHORTCUT_ID,
                title = NEW_TASK_SHORTCUT_TITLE,
                href = NEW_TASK_SHORTCUT_HREF,
            ),
        )
    }
    if (includeThreads) {
        for (thread in recents.take(MAX_RECENT_THREAD_SHORTCUTS)) {
            val href = threadShortcutHref(thread)
            // URI-encoded hrefs avoid env/thread id collisions that plain hyphen joins allow.
            add(
                LauncherShortcutAction(
                    id = "thread:$href",
                    title = threadShortcutLabel(thread),
                    href = href,
                ),
            )
        }
    }
}

/**
 * Percent-encodes [value] identically to JavaScript `encodeURIComponent` (ECMA-262 §19.2.6.5):
 * UTF-8 bytes remain unescaped only for `A-Z`, `a-z`, `0-9`, and `- _ . ! ~ * ' ( )`, while all
 * other bytes are formatted as uppercase `%XX`.
 */
internal fun encodeUriComponent(value: String): String {
    val bytes = value.toByteArray(Charsets.UTF_8)
    val encoded = StringBuilder(bytes.size)
    for (rawByte in bytes) {
        val code = rawByte.toInt() and 0xFF
        if (isUriComponentUnescaped(code)) {
            encoded.append(Char(code))
        } else {
            encoded.append('%')
            encoded.append(HEX_DIGITS[code ushr 4])
            encoded.append(HEX_DIGITS[code and 0x0F])
        }
    }
    return encoded.toString()
}

private fun isUriComponentUnescaped(code: Int): Boolean =
    (code in 'A'.code..'Z'.code) ||
        (code in 'a'.code..'z'.code) ||
        (code in '0'.code..'9'.code) ||
        code == '-'.code ||
        code == '_'.code ||
        code == '.'.code ||
        code == '!'.code ||
        code == '~'.code ||
        code == '*'.code ||
        code == '\''.code ||
        code == '('.code ||
        code == ')'.code
