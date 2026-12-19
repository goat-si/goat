package si.goat.mobile.features.reviewdecisions

import java.net.URI
import java.net.URISyntaxException
import java.net.URLDecoder

/**
 * Prompt links. packages/shared/src/promptLinks.ts:50-211,
 * apps/mobile/src/features/prompt-links/prompt-link-model.ts:28-47,
 * apps/mobile/src/features/prompt-links/usePromptLinkResolver.ts:281-336.
 */
data class PromptLinkAppPath(
    val path: String,
    val query: Map<String, String>,
)

data class SanitizedPrompt(
    val text: String,
    val removedHiddenCount: Int,
)

data class PullRequestRef(
    val owner: String,
    val name: String,
    val number: Int,
)

sealed interface PromptLinkParse {
    data class NewThread(
        val prompt: SanitizedPrompt,
        val repository: String?,
        val provider: String?,
        val model: String?,
    ) : PromptLinkParse

    data class ThreadPrompt(
        val environmentId: String,
        val threadId: String,
        val prompt: SanitizedPrompt,
    ) : PromptLinkParse

    data class PullRequest(
        val pullRequest: PullRequestRef,
        val prompt: SanitizedPrompt?,
    ) : PromptLinkParse

    data class MissingRepository(
        val owner: String,
        val name: String,
        val prompt: SanitizedPrompt?,
        val title: String,
        val choices: List<String>,
    ) : PromptLinkParse

    data class Refused(
        val title: String,
        val message: String,
    ) : PromptLinkParse
}

enum class LinkedDraftAction { FILL, KEEP, ASK }

object PromptLinksResolver {
    const val MAX_PROMPT_CHARS = 8_000
    const val LEGACY_HOSTED_ORIGIN = "https://app.t3.codes"

    private val appScheme = Regex("^(?:t3code|goat2?)(?:-[a-z]+)?$", RegexOption.IGNORE_CASE)
    private val threadPath = Regex("^/([^/]+)/([^/]+)/?$")
    private val ownerPattern = Regex("^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$")
    private val namePattern = Regex("^[A-Za-z0-9._-]{1,100}$")
    private val dotsOnly = Regex("^\\.+$" )
    private val githubRepo = Regex(
        "^https?://(?:www\\.)?github\\.com/([^/?#]+)/([^/?#]+)/?$",
        RegexOption.IGNORE_CASE,
    )
    private val shortRepo = Regex("^([^/\\s]+)/([^/\\s]+)$")
    private val githubPull = Regex(
        "^https?://(?:www\\.)?github\\.com/([^/?#]+)/([^/?#]+)/pull/(\\d+)(?:[/?#].*)?$",
        RegexOption.IGNORE_CASE,
    )
    private val shortPull = Regex("^([^/\\s#]+)/([^/\\s#]+)(?:/|#)(\\d+)$" )

    fun appPath(url: String, hostedOrigins: Set<String> = setOf(LEGACY_HOSTED_ORIGIN)): PromptLinkAppPath? {
        val uri = parseUri(url) ?: return null
        val scheme = uri.scheme ?: return null
        val query = parseQuery(uri.rawQuery)
        if (appScheme.matches(scheme)) {
            val host = uri.host ?: return null
            val path = uri.path ?: ""
            if (host == "new" && (path.isEmpty() || path == "/")) {
                return PromptLinkAppPath("/new", query)
            }
            if (host == "threads") {
                val thread = threadPath.matchEntire(path) ?: return null
                return PromptLinkAppPath("/${thread.groupValues[1]}/${thread.groupValues[2]}", query)
            }
            return null
        }
        if (!isHosted(uri, hostedOrigins)) return null
        val path = uri.path ?: return null
        if (path == "/new") return PromptLinkAppPath("/new", query)
        if ("prompt" in query) {
            val thread = threadPath.matchEntire(path) ?: return null
            return PromptLinkAppPath("/${thread.groupValues[1]}/${thread.groupValues[2]}", query)
        }
        return null
    }

    fun sanitizePrompt(raw: String): SanitizedPrompt {
        var hidden = 0
        val normalized = StringBuilder()
        var index = 0
        while (index < raw.length) {
            if (raw.startsWith("\r\n", index) || raw[index] == '\r' || raw[index] == '\u2028' || raw[index] == '\u2029') {
                normalized.append('\n')
                index += if (raw.startsWith("\r\n", index)) 2 else 1
                continue
            }
            val codePoint = raw.codePointAt(index)
            index += Character.charCount(codePoint)
            if (isHidden(codePoint)) hidden += 1 else normalized.appendCodePoint(codePoint)
        }
        val points = ArrayList<Int>()
        var cursor = 0
        val visible = normalized.toString()
        while (cursor < visible.length) {
            val codePoint = visible.codePointAt(cursor)
            points += codePoint
            cursor += Character.charCount(codePoint)
        }
        val kept = StringBuilder()
        for (pointIndex in points.indices) {
            val codePoint = points[pointIndex]
            if (codePoint == 0x200D) {
                val previous = points.getOrNull(pointIndex - 1)
                val next = points.getOrNull(pointIndex + 1)
                if (previous != null && next != null && isEmojiPart(previous) && isEmojiPart(next)) {
                    kept.appendCodePoint(codePoint)
                } else {
                    hidden += 1
                }
            } else {
                kept.appendCodePoint(codePoint)
            }
        }
        return SanitizedPrompt(kept.toString().trim(), hidden)
    }

    fun parseRepository(raw: String): String? {
        val trimmed = raw.trim()
        val match = githubRepo.matchEntire(trimmed) ?: shortRepo.matchEntire(trimmed) ?: return null
        return repositoryOf(match.groupValues[1], match.groupValues[2])?.let { "${it.first}/${it.second}" }
    }

    fun parsePullRequest(raw: String): PullRequestRef? {
        val trimmed = raw.trim()
        val match = githubPull.matchEntire(trimmed) ?: shortPull.matchEntire(trimmed) ?: return null
        val repository = repositoryOf(match.groupValues[1], match.groupValues[2]) ?: return null
        val number = match.groupValues[3].toLongOrNull() ?: return null
        if (number <= 0L || number > Int.MAX_VALUE) return null
        return PullRequestRef(repository.first, repository.second, number.toInt())
    }

    fun parseNewThreadLink(query: Map<String, String>): PromptLinkParse {
        val read = readPrompt(query)
        if (read is PromptRead.Bad) return PromptLinkParse.Refused("Could not open link", read.message)
        val prompt = (read as PromptRead.Ready).prompt
        val pullRaw = query["pr"]
        if (pullRaw != null) {
            val pullRequest = parsePullRequest(pullRaw)
                ?: return PromptLinkParse.Refused("Could not open link", "This link names a pull request GOAT cannot read.")
            return PromptLinkParse.PullRequest(pullRequest, prompt)
        }
        if (prompt == null) return PromptLinkParse.Refused("Could not open link", "This link has no prompt.")
        val repoRaw = query["repo"]
        val repository = if (repoRaw == null) null else parseRepository(repoRaw)
        if (repoRaw != null && repository == null) {
            return PromptLinkParse.Refused("Could not open link", "This link names a repository GOAT cannot read.")
        }
        return PromptLinkParse.NewThread(
            prompt = prompt,
            repository = repository,
            provider = query["provider"]?.trim()?.ifEmpty { null }?.lowercase(),
            model = query["model"]?.trim()?.ifEmpty { null },
        )
    }

    fun resolve(url: String, hasRepository: (String) -> Boolean = { true }): PromptLinkParse? {
        val app = appPath(url) ?: return null
        if (app.path == "/new") {
            return when (val parsed = parseNewThreadLink(app.query)) {
                is PromptLinkParse.NewThread ->
                    missingRepository(parsed.repository, parsed.prompt, parsed, hasRepository)
                is PromptLinkParse.PullRequest -> {
                    val name = "${parsed.pullRequest.owner}/${parsed.pullRequest.name}"
                    missingRepository(name, parsed.prompt, parsed, hasRepository)
                }
                else -> parsed
            }
        }
        val thread = threadPath.matchEntire(app.path) ?: return null
        if ("prompt" !in app.query) return null
        val read = readPrompt(app.query)
        return when (read) {
            is PromptRead.Bad -> PromptLinkParse.Refused("Could not open link", read.message)
            is PromptRead.Ready -> read.prompt?.let { prompt ->
                PromptLinkParse.ThreadPrompt(thread.groupValues[1], thread.groupValues[2], prompt)
            }
        }
    }

    fun linkedDraftAction(currentDraft: String, prompt: String): LinkedDraftAction = when {
        currentDraft.trim().isEmpty() -> LinkedDraftAction.FILL
        currentDraft == prompt -> LinkedDraftAction.KEEP
        else -> LinkedDraftAction.ASK
    }

    fun promptNotice(
        prompt: SanitizedPrompt,
        modelUnavailable: Boolean = false,
        pullRequestUnavailable: Int? = null,
    ): String {
        val lines = mutableListOf<String>()
        lines += if (prompt.removedHiddenCount > 0) {
            "This prompt had hidden characters, it may be malicious. They were removed. Read it before you send."
        } else {
            "This prompt came from a link. Read it before you send."
        }
        if (modelUnavailable) lines += "The requested model is not available, so your default is used."
        if (pullRequestUnavailable != null) {
            lines += "Pull request #$pullRequestUnavailable could not be loaded, so this task starts from your default branch."
        }
        return lines.joinToString("\n\n")
    }

    private fun missingRepository(
        repository: String?,
        prompt: SanitizedPrompt?,
        parsed: PromptLinkParse,
        hasRepository: (String) -> Boolean,
    ): PromptLinkParse {
        if (repository == null || hasRepository(repository)) return parsed
        val parts = repository.split('/', limit = 2)
        val owner = parts[0]
        val name = parts.getOrElse(1) { "" }
        val choices = if (prompt != null) {
            listOf("Cancel", "Use without project", "Clone")
        } else {
            listOf("Cancel", "Clone")
        }
        return PromptLinkParse.MissingRepository(
            owner = owner,
            name = name,
            prompt = prompt,
            title = "You don't have $owner/$name",
            choices = choices,
        )
    }

    private sealed interface PromptRead {
        data class Ready(val prompt: SanitizedPrompt?) : PromptRead
        data class Bad(val message: String) : PromptRead
    }

    private fun readPrompt(query: Map<String, String>): PromptRead {
        val raw = query["prompt"] ?: return PromptRead.Ready(null)
        if (raw.length > MAX_PROMPT_CHARS) {
            return PromptRead.Bad("This prompt is longer than 8,000 characters, so GOAT did not open it.")
        }
        val prompt = sanitizePrompt(raw)
        if (prompt.text.isEmpty() && prompt.removedHiddenCount > 0) {
            return PromptRead.Bad("This prompt had only hidden characters, so it may be malicious. GOAT did not open it.")
        }
        return PromptRead.Ready(if (prompt.text.isEmpty()) null else prompt)
    }

    private fun repositoryOf(owner: String, name: String): Pair<String, String>? {
        val trimmedName = name.replace(Regex("\\.git$", RegexOption.IGNORE_CASE), "")
        if (!ownerPattern.matches(owner) || !namePattern.matches(trimmedName) || dotsOnly.matches(trimmedName)) return null
        return owner to trimmedName
    }

    private fun parseUri(value: String): URI? = try {
        URI(value)
    } catch (_: URISyntaxException) {
        null
    }

    private fun isHosted(uri: URI, hostedOrigins: Set<String>): Boolean {
        val origin = originOf(uri) ?: return false
        val allowed = hostedOrigins + LEGACY_HOSTED_ORIGIN
        return allowed.any { candidate ->
            val parsed = parseUri(candidate) ?: return@any candidate.trimEnd('/') == origin
            originOf(parsed) == origin
        }
    }

    private fun originOf(uri: URI): String? {
        val scheme = uri.scheme ?: return null
        val host = uri.host ?: return null
        return if (uri.port == -1) "$scheme://$host" else "$scheme://$host:${uri.port}"
    }

    private fun parseQuery(raw: String?): Map<String, String> {
        if (raw.isNullOrEmpty()) return emptyMap()
        val values = linkedMapOf<String, String>()
        for (part in raw.split('&')) {
            if (part.isEmpty()) continue
            val split = part.indexOf('=')
            val key = decode(if (split < 0) part else part.substring(0, split))
            val value = decode(if (split < 0) "" else part.substring(split + 1))
            if (key !in values) values[key] = value
        }
        return values
    }

    private fun decode(value: String): String = try {
        URLDecoder.decode(value, "UTF-8")
    } catch (_: IllegalArgumentException) {
        value
    }

    private fun isEmojiPart(codePoint: Int): Boolean =
        codePoint in 0x1F000..0x1FAFF || codePoint in 0x2190..0x2BFF || codePoint == 0xFE0F

    private fun isHidden(codePoint: Int): Boolean = when {
        codePoint in 0x0000..0x0008 -> true
        codePoint == 0x000B || codePoint == 0x000C -> true
        codePoint in 0x000E..0x001F -> true
        codePoint in 0x007F..0x009F -> true
        codePoint == 0x00AD || codePoint == 0x034F || codePoint == 0x061C -> true
        codePoint == 0x115F || codePoint == 0x1160 || codePoint == 0x17B4 || codePoint == 0x17B5 -> true
        codePoint in 0x180B..0x180F -> true
        codePoint == 0x200B || codePoint == 0x200C || codePoint == 0x200E || codePoint == 0x200F -> true
        codePoint in 0x202A..0x202E -> true
        codePoint in 0x2060..0x206F -> true
        codePoint == 0x3164 -> true
        codePoint in 0xFE00..0xFE0D -> true
        codePoint == 0xFEFF || codePoint == 0xFFA0 -> true
        codePoint in 0xFFF0..0xFFFB -> true
        codePoint in 0x1BCA0..0x1BCA3 -> true
        codePoint in 0x1D173..0x1D17A -> true
        codePoint in 0xE0000..0xE0FFF -> true
        else -> false
    }
}
