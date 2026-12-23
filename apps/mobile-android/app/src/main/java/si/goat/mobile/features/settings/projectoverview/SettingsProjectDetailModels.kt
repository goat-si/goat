package si.goat.mobile.features.settings.projectoverview

import android.util.JsonReader
import android.util.JsonToken
import androidx.annotation.StringRes
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import java.io.StringReader
import java.text.BreakIterator

/** One project on one machine: the pair every edit is sent to. */
internal data class ProjectRef(val environmentId: String, val projectId: String)

/** Host `ProjectScript` (`project.rs`). [rawJson] keeps fields this build does not know, so an edit never drops them. */
internal data class ProjectScriptItem(
    val id: String,
    val name: String,
    val command: String,
    val icon: String = ProjectScripts.ICONS.first(),
    val runOnWorktreeCreate: Boolean = false,
    /** Wire `async`: false makes the agent wait for the setup script. Absent means it does not wait. */
    val runAsync: Boolean? = null,
    val runOnSettle: Boolean = false,
    val stopOnSettle: Boolean = false,
    val runAsCheck: Boolean = false,
    val checkInSharedCheckout: Boolean = false,
    val previewUrl: String? = null,
    val autoOpenPreview: Boolean = false,
    val rawJson: String = "{}",
) {
    fun toJson(): JSONObject = JSONObject(rawJson).apply {
        put("id", id)
        put("name", name)
        put("command", command)
        put("icon", icon)
        put("runOnWorktreeCreate", runOnWorktreeCreate)
        // The host refuses null for these, so an unset one is left out.
        putOrRemove("async", runAsync)
        putOrRemove("runOnSettle", runOnSettle.takeIf { it })
        putOrRemove("stopOnSettle", stopOnSettle.takeIf { it })
        putOrRemove("runAsCheck", runAsCheck.takeIf { it })
        putOrRemove("checkInSharedCheckout", checkInSharedCheckout.takeIf { it })
        putOrRemove("previewUrl", previewUrl)
        putOrRemove("autoOpenPreview", autoOpenPreview.takeIf { it })
    }

    private fun JSONObject.putOrRemove(key: String, value: Any?) {
        if (value == null) remove(key) else put(key, value)
    }
}

/** Host `TaskFolderMember`. The member's own scripts and secrets are kept as sent, and written back untouched. */
internal data class ProjectMemberFolder(
    val id: String,
    val path: String,
    val label: String,
    val primary: Boolean,
    val secretNames: List<String> = emptyList(),
    private val scriptsJson: String? = null,
    private val secretsJson: String? = null,
) {
    /** Names only: this value sits in UI state, which may be logged, and a reference says where a secret lives. */
    override fun toString(): String = "ProjectMemberFolder(id=$id, path=$path, primary=$primary, secretNames=$secretNames)"

    /** No scripts or secrets of its own, so dropping the entry loses nothing. */
    val carriesNothing: Boolean get() = scriptsJson == null && secretsJson == null

    /** `TaskFolderMemberInput`, which refuses unknown fields such as `isGit`. */
    fun toInputJson(path: String = this.path): JSONObject = JSONObject().apply {
        if (id.isNotEmpty()) put("id", id)
        put("path", path)
        if (label.isNotEmpty()) put("label", label)
        put("primary", primary)
        scriptsJson?.let { put("scripts", JSONArray(it)) }
        secretsJson?.let { put("secrets", JSONObject(it)) }
    }
}

/** Host `KnownProjectIcon`. */
internal sealed interface ProjectIconValue {
    data class Monogram(val text: String, val color: String) : ProjectIconValue
    data class Emoji(val emoji: String) : ProjectIconValue
    data class Symbol(val name: String, val color: String) : ProjectIconValue

    fun toJson(): JSONObject = when (this) {
        is Monogram -> JSONObject().put("kind", "monogram").put("text", text.trim()).put("color", color)
        is Emoji -> JSONObject().put("kind", "emoji").put("emoji", emoji.trim())
        is Symbol -> JSONObject().put("kind", "lucide").put("name", name.trim()).put("color", color)
    }
}

internal data class ProjectDetails(
    val id: String,
    val title: String,
    val workspaceRoot: String,
    val icon: ProjectIconValue? = null,
    /** False only when a person turned the checkout's `goat.json` actions off. */
    val repositoryActionsEnabled: Boolean = true,
    val scripts: List<ProjectScriptItem> = emptyList(),
    val members: List<ProjectMemberFolder> = emptyList(),
    val secretNames: List<String> = emptyList(),
    /** Null lets the computer choose. */
    val defaultModel: ProjectModel? = null,
    val workspaceMode: ProjectWorkspaceMode? = null,
    /** A mode this app does not know, shown as the computer wrote it. */
    val unknownWorkspaceMode: String? = null,
    val autoPull: Boolean = false,
) {
    val allSecretNames: List<String> get() = (secretNames + members.flatMap { it.secretNames }).distinct()
}

internal object ProjectDetailsCodec {
    /** A `projects` frame of the connected machine itself, or null for any other frame. */
    fun parseFrame(frame: JSONObject): List<ProjectDetails>? {
        if (frame.optString("type") != "projects" || !frame.isNull("machine")) return null
        return frame.optJSONArray("projects")?.objects()?.mapNotNull(::parseProject)
    }

    /** The updated project in an `update_project` answer. */
    fun parseAnswer(raw: String): ProjectDetails? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        return (root.optJSONObject("value") ?: root).optJSONObject("project")?.let(::parseProject)
    }

    fun parseProject(json: JSONObject): ProjectDetails? {
        val id = json.text("id") ?: return null
        return ProjectDetails(
            id = id,
            title = json.text("title") ?: id,
            workspaceRoot = json.text("workspaceRoot").orEmpty(),
            icon = json.optJSONObject("projectIcon")?.let(::parseIcon),
            repositoryActionsEnabled = json.optBoolean("repositoryActionsEnabled", true),
            scripts = json.optJSONArray("scripts")?.objects().orEmpty().mapNotNull { parseScript(it) },
            members = json.optJSONArray("memberRoots")?.objects().orEmpty().mapNotNull(::parseMember),
            secretNames = secretNames(json.optJSONObject("secrets")),
            defaultModel = json.optJSONObject("defaultModelSelection")?.let { chosen ->
                chosen.text("model")?.let { model -> ProjectModel(chosen.text("instanceId").orEmpty(), model) }
            },
            workspaceMode = ProjectWorkspaceMode.entries.firstOrNull { it.wire == json.text("defaultThreadEnvMode") },
            unknownWorkspaceMode = json.text("defaultThreadEnvMode")?.takeIf { wire -> ProjectWorkspaceMode.entries.none { it.wire == wire } },
            autoPull = json.optBoolean("autoPull", false),
        )
    }

    fun parseScript(json: JSONObject, fallbackId: String? = null): ProjectScriptItem? {
        val name = json.text("name") ?: return null
        val command = json.text("command") ?: return null
        return ProjectScriptItem(
            id = json.text("id") ?: fallbackId ?: return null,
            name = name,
            command = command,
            icon = json.text("icon") ?: ProjectScripts.ICONS.first(),
            runOnWorktreeCreate = json.optBoolean("runOnWorktreeCreate"),
            runAsync = if (json.isNull("async")) null else json.optBoolean("async", true),
            runOnSettle = json.optBoolean("runOnSettle"),
            stopOnSettle = json.optBoolean("stopOnSettle"),
            runAsCheck = json.optBoolean("runAsCheck"),
            checkInSharedCheckout = json.optBoolean("checkInSharedCheckout"),
            previewUrl = json.text("previewUrl"),
            autoOpenPreview = json.optBoolean("autoOpenPreview"),
            rawJson = json.toString(),
        )
    }

    private fun parseMember(json: JSONObject): ProjectMemberFolder? {
        val secrets = json.optJSONObject("secrets")
        return ProjectMemberFolder(
            id = json.text("id").orEmpty(),
            path = json.text("path") ?: return null,
            label = json.text("label").orEmpty(),
            primary = json.optBoolean("primary"),
            secretNames = secretNames(secrets),
            scriptsJson = json.optJSONArray("scripts")?.toString(),
            secretsJson = secrets?.toString(),
        )
    }

    private fun parseIcon(json: JSONObject): ProjectIconValue? {
        val color = json.text("color") ?: ProjectIcons.DEFAULT_COLOR
        return when (json.text("kind")) {
            "monogram" -> json.text("text")?.let { ProjectIconValue.Monogram(it, color) }
            "emoji" -> json.text("emoji")?.let { ProjectIconValue.Emoji(it) }
            "lucide" -> json.text("name")?.let { ProjectIconValue.Symbol(it, color) }
            else -> null
        }
    }

    /** Names only: the reference beside each one says where the value lives and stays out of the UI state. */
    private fun secretNames(secrets: JSONObject?): List<String> =
        secrets?.optJSONArray("env")?.objects().orEmpty().mapNotNull { it.text("key") }

    internal fun JSONArray.objects(): List<JSONObject> = (0 until length()).mapNotNull(::optJSONObject)

    internal fun JSONObject.text(key: String): String? =
        if (isNull(key)) null else optString(key).trim().ifEmpty { null }
}

/** What a checkout's `goat.json` (or older `t3.json`) declares. */
internal sealed interface RepositoryActions {
    data object Loading : RepositoryActions
    data object Missing : RepositoryActions
    data object Unreadable : RepositoryActions
    data class Invalid(val path: String) : RepositoryActions
    data class Declared(val path: String, val scripts: List<ProjectScriptItem>) : RepositoryActions

    companion object {
        /** In the order the host looks: a present `goat.json` wins even when it is broken. */
        val FILES = listOf("goat.json", "t3.json")

        /** Null when the file does not exist. */
        fun parseFile(path: String, answer: String): RepositoryActions? {
            val root = runCatching { JSONObject(answer) }.getOrNull() ?: return Unreadable
            val value = root.optJSONObject("value") ?: root
            val file = value.optJSONObject("workspaceFile") ?: value
            if (!file.optBoolean("exists", true)) return null
            if (!file.has("contents")) return Unreadable
            if (file.optBoolean("truncated")) return Invalid(path)
            val json = parseContents(file.getString("contents")) ?: return Invalid(path)
            if (json.isNull("scripts")) return Declared(path, emptyList())
            val declared = json.optJSONArray("scripts") ?: return Invalid(path)
            val scripts = (0 until declared.length()).map { index ->
                declared.optJSONObject(index)?.let { ProjectDetailsCodec.parseScript(it, "file-$index") } ?: return Invalid(path)
            }
            return Declared(path, scripts)
        }

        // Strings are matched first, so a comment marker or comma inside one stays.
        private const val QUOTED = """("[^"\\]*+(?:\\.[^"\\]*+)*+")"""
        private val COMMENTS = Regex(QUOTED + """|//[^\r\n]*|/\*[\s\S]*?\*/""")
        private val TRAILING_COMMAS = Regex(QUOTED + """|,(\s*[\}\]])""")

        /**
         * The host's rule (`strip_lenient_json`, `goat_file.rs`): JSON plus comments and trailing commas, nothing
         * looser. `JSONObject` alone refuses trailing commas and lets unquoted names through, so the page would
         * disagree with what the host runs.
         */
        private fun parseContents(contents: String): JSONObject? = runCatching {
            val json = contents
                .replace(COMMENTS) { it.groups[1]?.value ?: " " }
                .replace(TRAILING_COMMAS) { it.groups[1]?.value ?: it.groups[2]?.value.orEmpty() }
            JsonReader(StringReader(json)).use { reader ->
                reader.skipValue()
                check(reader.peek() == JsonToken.END_DOCUMENT)
            }
            JSONObject(json)
        }.getOrNull()
    }
}

/** The editor's fields for one script (web `ScriptDraft`). */
internal data class ProjectScriptDraft(
    val name: String = "",
    val command: String = "",
    val icon: String = ProjectScripts.ICONS.first(),
    val runOnWorktreeCreate: Boolean = false,
    val waitForSetup: Boolean = false,
    val runOnSettle: Boolean = false,
    val stopOnSettle: Boolean = false,
    val runAsCheck: Boolean = false,
    val checkInSharedCheckout: Boolean = false,
    val previewUrl: String = "",
    val autoOpenPreview: Boolean = false,
) {
    companion object {
        fun of(script: ProjectScriptItem) = ProjectScriptDraft(
            name = script.name,
            command = script.command,
            icon = script.icon,
            runOnWorktreeCreate = script.runOnWorktreeCreate,
            waitForSetup = script.runOnWorktreeCreate && script.runAsync == false,
            runOnSettle = script.runOnSettle,
            stopOnSettle = script.stopOnSettle,
            runAsCheck = script.runAsCheck,
            checkInSharedCheckout = script.runAsCheck && script.checkInSharedCheckout,
            previewUrl = script.previewUrl.orEmpty(),
            autoOpenPreview = script.previewUrl != null && script.autoOpenPreview,
        )
    }
}

/** Script rules shared with web `projectHelpers.ts`. */
internal object ProjectScripts {
    val ICONS = listOf("play", "test", "lint", "configure", "build", "debug")
    private const val MAX_ID_LENGTH = 24

    @StringRes
    fun iconLabel(icon: String): Int = when (icon) {
        "test" -> R.string.settings_project_script_icon_test
        "lint" -> R.string.settings_project_script_icon_lint
        "configure" -> R.string.settings_project_script_icon_configure
        "build" -> R.string.settings_project_script_icon_build
        "debug" -> R.string.settings_project_script_icon_debug
        else -> R.string.settings_project_script_icon_play
    }

    @StringRes
    fun problem(draft: ProjectScriptDraft): Int? = when {
        draft.name.isBlank() -> R.string.settings_project_script_err_name
        draft.command.isBlank() -> R.string.settings_project_script_err_command
        else -> null
    }

    /** Ids are unique across the machine's projects, as on web. */
    fun newId(name: String, taken: Set<String>): String {
        val base = name.trim().lowercase().replace(Regex("[^a-z0-9]+"), "-").trim('-')
            .take(MAX_ID_LENGTH).trimEnd('-').ifEmpty { "script" }
        if (base !in taken) return base
        return generateSequence(2) { it + 1 }
            .map { number -> base.take(MAX_ID_LENGTH - "-$number".length).trimEnd('-') + "-$number" }
            .first { it !in taken }
    }

    /**
     * The whole next list, because the host replaces the list it has. One script holds each of the setup, settle
     * and check roles, so the script that had a claimed role gives it up.
     */
    fun upsert(current: List<ProjectScriptItem>, draft: ProjectScriptDraft, editingId: String?, taken: Set<String>): List<ProjectScriptItem> {
        val before = current.firstOrNull { it.id == editingId }
        val previewUrl = draft.previewUrl.trim().ifEmpty { null }
        val saved = ProjectScriptItem(
            id = editingId ?: newId(draft.name, taken + current.map { it.id }),
            name = draft.name.trim(),
            command = draft.command.trim(),
            icon = draft.icon,
            runOnWorktreeCreate = draft.runOnWorktreeCreate,
            runAsync = if (draft.runOnWorktreeCreate && draft.waitForSetup) false else null,
            runOnSettle = draft.runOnSettle,
            stopOnSettle = draft.stopOnSettle,
            runAsCheck = draft.runAsCheck,
            checkInSharedCheckout = draft.runAsCheck && draft.checkInSharedCheckout,
            previewUrl = previewUrl,
            autoOpenPreview = previewUrl != null && draft.autoOpenPreview,
            rawJson = before?.rawJson ?: "{}",
        )
        val others = current.map { if (it.id == editingId) saved else it.releaseRolesOf(saved) }
        return if (before == null) others + saved else others
    }

    fun setupOwner(scripts: List<ProjectScriptItem>, editingId: String?) = scripts.firstOrNull { it.id != editingId && it.runOnWorktreeCreate }
    fun settleOwner(scripts: List<ProjectScriptItem>, editingId: String?) = scripts.firstOrNull { it.id != editingId && it.runOnSettle }
    fun checkOwner(scripts: List<ProjectScriptItem>, editingId: String?) = scripts.firstOrNull { it.id != editingId && it.runAsCheck }

    /** String resources naming what a script does by itself. */
    fun badges(script: ProjectScriptItem): List<Int> = listOfNotNull(
        when {
            !script.runOnWorktreeCreate -> null
            script.runAsync == false -> R.string.settings_project_badge_setup_waits
            else -> R.string.settings_project_badge_setup
        },
        R.string.settings_project_badge_settle.takeIf { script.runOnSettle },
        R.string.settings_project_badge_stop_settle.takeIf { script.stopOnSettle },
        when {
            !script.runAsCheck -> null
            script.checkInSharedCheckout -> R.string.settings_project_badge_check_shared
            else -> R.string.settings_project_badge_check
        },
        when {
            script.previewUrl == null -> null
            script.autoOpenPreview -> R.string.settings_project_badge_preview_auto
            else -> R.string.settings_project_badge_preview
        },
    )

    private fun ProjectScriptItem.releaseRolesOf(saved: ProjectScriptItem): ProjectScriptItem {
        var next = this
        if (saved.runOnWorktreeCreate && runOnWorktreeCreate) next = next.copy(runOnWorktreeCreate = false, runAsync = null)
        if (saved.runOnSettle && runOnSettle) next = next.copy(runOnSettle = false)
        if (saved.runAsCheck && runAsCheck) next = next.copy(runAsCheck = false, checkInSharedCheckout = false)
        return next
    }
}

/** Icon choices and checks (web `projectHelpers.ts`, host `KnownProjectIcon`). */
internal object ProjectIcons {
    const val DEFAULT_COLOR = "blue"
    private const val MAX_TEXT_LENGTH = 32
    private val MONOGRAM = Regex("^[\\p{L}\\p{N}][\\p{L}\\p{N}\\p{M}\u200c\u200d]*$")

    val SYMBOLS: Map<String, Int> = linkedMapOf(
        "folder" to R.string.settings_project_symbol_folder,
        "code" to R.string.settings_project_symbol_code,
        "terminal" to R.string.settings_project_symbol_terminal,
        "globe" to R.string.settings_project_symbol_globe,
        "database" to R.string.settings_project_symbol_database,
        "cpu" to R.string.settings_project_symbol_cpu,
        "box" to R.string.settings_project_symbol_box,
        "layers" to R.string.settings_project_symbol_layers,
        "wrench" to R.string.settings_project_symbol_wrench,
        "book" to R.string.settings_project_symbol_book,
    )

    val COLORS: Map<String, Int> = linkedMapOf(
        "gray" to R.string.settings_project_color_gray,
        "red" to R.string.settings_project_color_red,
        "orange" to R.string.settings_project_color_orange,
        "amber" to R.string.settings_project_color_amber,
        "yellow" to R.string.settings_project_color_yellow,
        "lime" to R.string.settings_project_color_lime,
        "green" to R.string.settings_project_color_green,
        "emerald" to R.string.settings_project_color_emerald,
        "teal" to R.string.settings_project_color_teal,
        "cyan" to R.string.settings_project_color_cyan,
        "sky" to R.string.settings_project_color_sky,
        "blue" to R.string.settings_project_color_blue,
        "indigo" to R.string.settings_project_color_indigo,
        "violet" to R.string.settings_project_color_violet,
        "purple" to R.string.settings_project_color_purple,
        "fuchsia" to R.string.settings_project_color_fuchsia,
        "pink" to R.string.settings_project_color_pink,
        "rose" to R.string.settings_project_color_rose,
    )

    @StringRes
    fun problem(icon: ProjectIconValue): Int? = when (icon) {
        is ProjectIconValue.Monogram -> icon.text.trim().let { text ->
            when {
                text.isEmpty() -> R.string.settings_project_icon_err_monogram_empty
                text.length > MAX_TEXT_LENGTH || graphemes(text) > 2 -> R.string.settings_project_icon_err_monogram_long
                !MONOGRAM.matches(text) -> R.string.settings_project_icon_err_monogram_start
                else -> null
            }
        }
        is ProjectIconValue.Emoji -> icon.emoji.trim().let { emoji ->
            when {
                emoji.isEmpty() -> R.string.settings_project_icon_err_emoji_empty
                emoji.length > MAX_TEXT_LENGTH -> R.string.settings_project_icon_err_emoji_long
                else -> null
            }
        }
        is ProjectIconValue.Symbol -> R.string.settings_project_icon_err_symbol.takeIf { icon.name.isBlank() }
    }

    /** Two starting letters for a new monogram, as web suggests. */
    fun suggestedMonogram(title: String): String {
        val words = title.trim().split(Regex("[\\s\\-_/]+")).filter { it.isNotEmpty() }
        val letters = if (words.size >= 2) firstLetter(words[0]) + firstLetter(words[1]) else firstLetters(words.firstOrNull().orEmpty(), 2)
        return letters.uppercase().ifEmpty { "P" }
    }

    private fun firstLetter(word: String) = firstLetters(word, 1)

    private fun firstLetters(word: String, count: Int): String =
        word.substring(0, word.offsetByCodePoints(0, count.coerceAtMost(word.codePointCount(0, word.length))))

    private fun graphemes(text: String): Int {
        val breaks = BreakIterator.getCharacterInstance().apply { setText(text) }
        return generateSequence { breaks.next().takeIf { it != BreakIterator.DONE } }.count()
    }
}

/** Folder rules the phone can check before asking the host, which resolves and verifies the real folder. */
internal object ProjectFolders {
    const val MAX_MEMBERS = 16
    private val WINDOWS_ROOT = Regex("^(?:[A-Za-z]:[\\\\/]|\\\\\\\\).*")

    fun isFullPath(path: String): Boolean =
        path.startsWith("/") || path == "~" || path.startsWith("~/") || WINDOWS_ROOT.matches(path)

    /** The members to send with a new root: a task folder's primary member is its root, so both move together. */
    fun membersForRoot(members: List<ProjectMemberFolder>, root: String): JSONArray =
        JSONArray(members.map { it.toInputJson(if (it.primary) root else it.path) })
}
