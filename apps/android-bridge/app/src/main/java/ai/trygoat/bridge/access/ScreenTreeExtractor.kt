package ai.trygoat.bridge.access

import ai.trygoat.bridge.notify.ProtectedTextMatcher
import ai.trygoat.bridge.notify.ProtectedTextMatcher.CodeWords

class ScreenElement(
    val ref: String,
    val node: UiNode,
    val role: String,
    val text: String?,
    val contentDescription: String?,
    val bounds: Bounds,
    val isPasswordField: Boolean,
    val isIconOnly: Boolean,
)

class ScreenTree(
    val elements: List<ScreenElement>,
    /** Areas a screenshot must paint over. */
    val hiddenAreas: List<Bounds>,
    val protectedTextHashes: List<String>,
)

/** Turns the windows a host may see into a flat list, top window first and breadth first inside a window. */
class ScreenTreeExtractor(private val policy: ScreenPolicy, private val matcher: ProtectedTextMatcher) {
    /** Throws when [deadline] ends first. A part of the screen is never passed off as all of it. */
    fun extract(read: ScreenRead, deadline: PassDeadline): ScreenTree {
        val keyboardTop = read.inputMethodTop ?: read.size.height
        val area = Bounds(0, 0, read.size.width, minOf(read.size.height, keyboardTop))
        val hidden = ArrayList<Bounds>()
        val found = ArrayList<UiNode>()
        for (window in read.windows) {
            deadline.check()
            if (window.kind == WindowKind.INPUT_METHOD) {
                // Suggestions can show a code, the clipboard or what is being typed.
                hidden += window.bounds.intersect(read.size.bounds)
                continue
            }
            if (window.kind == WindowKind.OTHER) continue
            if (policy.isProtected(window, read.size)) {
                hidden += window.bounds.intersect(read.size.bounds)
                continue
            }
            if (policy.hidesElements(window)) continue
            window.root?.let { collect(it, area, found, hidden, deadline) }
        }
        val mentionsCode = found.any { node ->
            deadline.check()
            matcher.mentionsCode(node.text) || matcher.mentionsCode(node.contentDescription)
        }
        val words = if (mentionsCode) CodeWords.ELSEWHERE_ON_SCREEN else CodeWords.NONE
        val hashes = LinkedHashSet<String>()
        // A code can sit in any element, so all of them are scanned, also those that do not fit into the answer.
        val described = found.map { node ->
            deadline.check()
            describe(node, area, read.size, words, hidden, hashes)
        }
        val elements = choose(described, area).mapIndexed { index, it -> it.toElement("@e" + (index + 1)) }
        return ScreenTree(elements, hidden.filterNot { it.isEmpty }, hashes.toList())
    }

    private fun collect(
        root: UiNode,
        area: Bounds,
        found: MutableList<UiNode>,
        hidden: MutableList<Bounds>,
        deadline: PassDeadline,
    ) {
        val queue = ArrayDeque<UiNode>()
        queue += root
        var visited = 0
        while (queue.isNotEmpty() && visited < MAX_VISITED) {
            deadline.check()
            val node = queue.removeFirst()
            visited++
            val withheld = PasswordFields.isPassword(node) || node.isDataSensitive
            if (withheld && node.isVisible) hidden += node.bounds
            if (node.isVisible && !node.bounds.intersect(area).isEmpty && isUseful(node)) found += node
            // What is inside a withheld field can repeat its content.
            if (!withheld) queue += node.children(deadline)
        }
        // Whatever was not reached cannot be checked for codes, so its area is painted over in a screenshot.
        queue.forEach { if (it.isVisible) hidden += it.bounds }
    }

    private fun isUseful(node: UiNode): Boolean =
        node.isClickable || node.isEditable || node.isScrollable || PasswordFields.isPassword(node) ||
            !node.text.isNullOrBlank() || !node.contentDescription.isNullOrBlank()

    private class Described(
        val node: UiNode,
        val role: String,
        val text: String?,
        val description: String?,
        val bounds: Bounds,
        val password: Boolean,
        val iconOnly: Boolean,
    ) {
        fun toElement(ref: String) = ScreenElement(ref, node, role, text, description, bounds, password, iconOnly)
    }

    private fun describe(
        node: UiNode,
        area: Bounds,
        size: ScreenSize,
        words: CodeWords,
        hidden: MutableList<Bounds>,
        hashes: MutableSet<String>,
    ): Described {
        val bounds = node.bounds.intersect(area)
        val password = PasswordFields.isPassword(node)
        if (password || node.isDataSensitive) {
            return Described(node, if (password) "password_field" else role(node), null, null, bounds, password, false)
        }
        fun clean(raw: CharSequence?): String? {
            if (raw.isNullOrBlank()) return null
            val scan = matcher.scan(raw, words)
            if (scan.hashes.isNotEmpty()) {
                hashes += scan.hashes
                hidden += node.bounds
            }
            return scan.text.take(MAX_TEXT)
        }
        val text = clean(node.text)
        val description = clean(node.contentDescription)
        val iconOnly = text == null && isIconSized(node, size)
        return Described(node, role(node), text, description, bounds, false, iconOnly)
    }

    /** When there are too many elements, the controls at the bottom edge stay: that is where apps put their navigation. */
    private fun choose(all: List<Described>, area: Bounds): List<Described> {
        if (all.size <= MAX_ELEMENTS) return all
        val bottomStart = area.bottom - area.height * BOTTOM_SHARE
        val bottomBar = all.filter { it.node.isClickable && it.bounds.centerY >= bottomStart }.take(MAX_BOTTOM)
        val kept = HashSet(bottomBar)
        for (item in all) {
            if (kept.size >= MAX_ELEMENTS) break
            kept += item
        }
        return all.filter { it in kept }
    }

    private fun isIconSized(node: UiNode, size: ScreenSize): Boolean {
        val limit = ICON_DP * size.density
        val image = node.className.endsWith("ImageView") || node.className.endsWith("ImageButton")
        return image && node.bounds.width <= limit && node.bounds.height <= limit
    }

    private fun role(node: UiNode): String {
        val name = node.className.substringAfterLast('.')
        return when {
            node.isEditable -> "text_field"
            name.contains("Switch") || name.contains("ToggleButton") -> "switch"
            name.contains("CheckBox") -> "checkbox"
            name.contains("RadioButton") -> "radio"
            name.contains("ImageButton") || name.endsWith("Button") -> "button"
            name.contains("ImageView") -> "image"
            name.contains("SeekBar") -> "slider"
            name.contains("ProgressBar") -> "progress"
            name.contains("WebView") -> "web"
            node.isScrollable -> "list"
            node.isClickable -> "button"
            !node.text.isNullOrBlank() -> "text"
            else -> "view"
        }
    }

    companion object {
        const val MAX_ELEMENTS = 300
        private const val MAX_BOTTOM = 40
        private const val MAX_VISITED = 4000
        private const val MAX_TEXT = 500
        private const val BOTTOM_SHARE = 0.15f
        private const val ICON_DP = 48
    }
}

