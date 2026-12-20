package si.goat.mobile.features.threads.newtask

/** RN `PROMPT_LINK_MAX_PROMPT_LENGTH` (packages/shared/src/promptLinks.ts:5). */
const val PROMPT_LINK_MAX_PROMPT_LENGTH = 8_000

/** The params of `goat2://new?...` that carry a prompt link (prompt-link-model.ts:3). */
val PROMPT_LINK_PARAM_KEYS = listOf("prompt", "repo", "pr", "provider", "model")

data class PromptLinkRepository(val owner: String, val name: String) {
    val fullName: String get() = "$owner/$name"
}

data class LinkedPrompt(val text: String, val hiddenCharacters: Int)

sealed interface NewThreadLink {
    val prompt: LinkedPrompt?

    data class New(
        override val prompt: LinkedPrompt,
        val repository: PromptLinkRepository?,
        val provider: String?,
        val model: String?,
    ) : NewThreadLink

    data class PullRequest(
        val repository: PromptLinkRepository,
        val number: Int,
        override val prompt: LinkedPrompt?,
    ) : NewThreadLink
}

sealed interface PromptLinkResult {
    data class Ok(val link: NewThreadLink) : PromptLinkResult
    data class Error(val message: String) : PromptLinkResult
}

/** RN HIDDEN_CHARACTERS (promptLinks.ts:41-43): characters that hide instructions from the person reading. */
internal fun isHiddenCharacter(codePoint: Int): Boolean = when (codePoint) {
    in 0x0000..0x0008, 0x000B, 0x000C, in 0x000E..0x001F, in 0x007F..0x009F, 0x00AD, 0x034F, 0x061C,
    0x115F, 0x1160, 0x17B4, 0x17B5, in 0x180B..0x180F, 0x200B, 0x200C, 0x200E, 0x200F, in 0x202A..0x202E,
    in 0x2060..0x206F, 0x3164, in 0xFE00..0xFE0D, 0xFEFF, 0xFFA0, in 0xFFF0..0xFFFB, in 0x1BCA0..0x1BCA3,
    in 0x1D173..0x1D17A, in 0xE0000..0xE0FFF,
    -> true
    else -> false
}

private fun isEmojiPart(codePoint: Int?): Boolean = codePoint != null &&
    (codePoint in 0x1F000..0x1FAFF || codePoint in 0x2190..0x2BFF || codePoint == 0xFE0F)

/** RN `sanitizeLinkedPrompt` (promptLinks.ts:51-71): drops hidden characters and keeps emoji joiners. */
fun sanitizeLinkedPrompt(raw: String): LinkedPrompt {
    var hidden = 0
    val normalized = raw.replace(Regex("""\r\n?|[\u2028\u2029]"""), "\n")
    val visible = ArrayList<Int>()
    var index = 0
    while (index < normalized.length) {
        val codePoint = normalized.codePointAt(index)
        index += Character.charCount(codePoint)
        if (isHiddenCharacter(codePoint)) hidden++ else visible += codePoint
    }
    val text = StringBuilder()
    visible.forEachIndexed { position, codePoint ->
        val kept = codePoint != 0x200D ||
            (isEmojiPart(visible.getOrNull(position - 1)) && isEmojiPart(visible.getOrNull(position + 1)))
        if (kept) text.appendCodePoint(codePoint) else hidden++
    }
    return LinkedPrompt(text.toString().trim(), hidden)
}

private val OWNER = Regex("""^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$""")
private val NAME = Regex("""^[A-Za-z0-9._-]{1,100}$""")

private fun repositoryOf(owner: String, name: String): PromptLinkRepository? {
    val trimmedName = name.replace(Regex("""\.git$""", RegexOption.IGNORE_CASE), "")
    if (!OWNER.matches(owner) || !NAME.matches(trimmedName) || Regex("""^\.+$""").matches(trimmedName)) return null
    return PromptLinkRepository(owner, trimmedName)
}

/** RN `parsePromptLinkRepository`: `owner/name` or a GitHub URL. */
fun parsePromptLinkRepository(value: String): PromptLinkRepository? {
    val trimmed = value.trim()
    val match = Regex("""^https?://(?:www\.)?github\.com/([^/?#]+)/([^/?#]+)/?$""", RegexOption.IGNORE_CASE).find(trimmed)
        ?: Regex("""^([^/\s]+)/([^/\s]+)$""").find(trimmed)
        ?: return null
    return repositoryOf(match.groupValues[1], match.groupValues[2])
}

private fun parsePromptLinkPullRequest(value: String): Pair<PromptLinkRepository, Int>? {
    val trimmed = value.trim()
    val match = Regex("""^https?://(?:www\.)?github\.com/([^/?#]+)/([^/?#]+)/pull/(\d+)(?:[/?#].*)?$""", RegexOption.IGNORE_CASE)
        .find(trimmed)
        ?: Regex("""^([^/\s#]+)/([^/\s#]+)(?:/|#)(\d+)$""").find(trimmed)
        ?: return null
    val repository = repositoryOf(match.groupValues[1], match.groupValues[2]) ?: return null
    val number = match.groupValues[3].toIntOrNull()?.takeIf { it > 0 } ?: return null
    return repository to number
}

private sealed interface PromptRead {
    data class Value(val prompt: LinkedPrompt?) : PromptRead
    data class Refused(val message: String) : PromptRead
}

private fun readPrompt(params: Map<String, String>): PromptRead {
    val raw = params["prompt"] ?: return PromptRead.Value(null)
    if (raw.length > PROMPT_LINK_MAX_PROMPT_LENGTH) {
        return PromptRead.Refused("This prompt is longer than 8,000 characters, so GOAT did not open it.")
    }
    val prompt = sanitizeLinkedPrompt(raw)
    if (prompt.text.isEmpty() && prompt.hiddenCharacters > 0) {
        return PromptRead.Refused("This prompt had only hidden characters, so it may be malicious. GOAT did not open it.")
    }
    return PromptRead.Value(prompt.takeIf { it.text.isNotEmpty() })
}

/** The prompt-link params of a route, or null when it carries none (promptLinkSearchFromParams). */
fun promptLinkParams(params: Map<String, String>): Map<String, String>? =
    params.filterKeys { it in PROMPT_LINK_PARAM_KEYS }.takeIf { it.isNotEmpty() }

/** RN `parseNewThreadLink` (promptLinks.ts:124-153). */
fun parseNewThreadLink(params: Map<String, String>): PromptLinkResult {
    val prompt = when (val read = readPrompt(params)) {
        is PromptRead.Refused -> return PromptLinkResult.Error(read.message)
        is PromptRead.Value -> read.prompt
    }
    params["pr"]?.let { raw ->
        val (repository, number) = parsePromptLinkPullRequest(raw)
            ?: return PromptLinkResult.Error("This link names a pull request GOAT cannot read.")
        return PromptLinkResult.Ok(NewThreadLink.PullRequest(repository, number, prompt))
    }
    prompt ?: return PromptLinkResult.Error("This link has no prompt.")
    val repo = params["repo"]
    val repository = repo?.let(::parsePromptLinkRepository)
    if (repo != null && repository == null) {
        return PromptLinkResult.Error("This link names a repository GOAT cannot read.")
    }
    return PromptLinkResult.Ok(
        NewThreadLink.New(
            prompt = prompt,
            repository = repository,
            provider = params["provider"]?.trim()?.takeIf(String::isNotEmpty)?.lowercase(),
            model = params["model"]?.trim()?.takeIf(String::isNotEmpty),
        ),
    )
}

/** RN `promptLinkNotice` (prompt-link-model.ts:24-42): shown as "Prompt from a link". */
fun promptLinkNotice(hiddenCharacters: Int, modelUnavailable: Boolean = false, pullRequestUnavailable: Int? = null): String =
    listOfNotNull(
        if (hiddenCharacters > 0) {
            "This prompt had hidden characters, it may be malicious. They were removed. Read it before you send."
        } else {
            "This prompt came from a link. Read it before you send."
        },
        "The requested model is not available, so your default is used.".takeIf { modelUnavailable },
        pullRequestUnavailable?.let {
            "Pull request #$it could not be loaded, so this task starts from your default branch."
        },
    ).joinToString("\n\n")

/** RN `findPromptLinkProjects` (client-runtime promptLinks.ts:27-37): projects whose repository is the linked one. */
fun findPromptLinkProjects(projects: List<si.goat.mobile.core.models.NewTaskProject>, repository: PromptLinkRepository) =
    projects.filter { it.repositoryKey?.lowercase() == "github.com/" + repository.fullName.lowercase() }
