package si.goat.mobile.features.reviewdecisions

import java.net.URI
import java.net.URISyntaxException
import java.net.URLDecoder
import java.net.URLEncoder
import si.goat.mobile.features.newtask.NewThreadLink
import si.goat.mobile.features.newtask.PROMPT_LINK_MAX_PROMPT_LENGTH
import si.goat.mobile.features.newtask.PROMPT_LINK_PARAM_KEYS
import si.goat.mobile.features.newtask.PromptLinkRepository
import si.goat.mobile.features.newtask.PromptLinkResult
import si.goat.mobile.features.newtask.parseNewThreadLink as parseNewTaskThreadLink
import si.goat.mobile.features.newtask.parsePromptLinkRepository
import si.goat.mobile.features.newtask.promptLinkNotice
import si.goat.mobile.features.newtask.sanitizeLinkedPrompt

/**
 * Prompt link helpers that complement lane A9 (`features/newtask/NewTaskPromptLink.kt`).
 *
 * New-thread link parsing, repository validation, hidden-character sanitization, and notice text
 * delegate directly to A9 (`NewTaskPromptLink.kt`) so no parsing logic is duplicated.
 * This file retains only what A9 does not provide:
 * - app-scheme + hosted-origin path extraction (`packages/shared/src/promptLinks.ts:193-217`)
 * - `withoutPromptLinkParams` and `buildNewThreadLink` (`packages/shared/src/promptLinks.ts:162-187`)
 * - existing-thread `?prompt=` parsing (`packages/shared/src/promptLinks.ts:158-160`)
 * - `linkedDraftAction` (`apps/mobile/src/features/prompt-links/prompt-link-model.ts:44-47`)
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

sealed interface ThreadPromptParse {
    data class Ready(val prompt: SanitizedPrompt?) : ThreadPromptParse
    data class Refused(val message: String) : ThreadPromptParse
}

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
    const val MAX_PROMPT_CHARS = PROMPT_LINK_MAX_PROMPT_LENGTH
    const val PRODUCTION_SCHEME = "goat2"
    const val LEGACY_HOSTED_ORIGIN = "https://app.t3.codes"

    private val appScheme = Regex("^(?:t3code|goat2?)(?:-[a-z]+)?$", RegexOption.IGNORE_CASE)
    private val threadPath = Regex("^/([^/]+)/([^/]+)/?$")

    /** RN `promptLinkAppPath` (packages/shared/src/promptLinks.ts:193-211). */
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

    /** Delegates to A9 `sanitizeLinkedPrompt` (features/newtask/NewTaskPromptLink.kt:51-68). */
    fun sanitizePrompt(raw: String): SanitizedPrompt {
        val sanitized = sanitizeLinkedPrompt(raw)
        return SanitizedPrompt(text = sanitized.text, removedHiddenCount = sanitized.hiddenCharacters)
    }

    /** Delegates to A9 `parsePromptLinkRepository` (features/newtask/NewTaskPromptLink.kt:80-86). */
    fun parseRepository(raw: String): String? = parsePromptLinkRepository(raw)?.fullName

    /** Delegates to A9 `parseNewThreadLink` (features/newtask/NewTaskPromptLink.kt:121-145). */
    fun parseNewThreadLink(query: Map<String, String>): PromptLinkParse =
        when (val result = parseNewTaskThreadLink(query)) {
            is PromptLinkResult.Error -> PromptLinkParse.Refused("Could not open link", result.message)
            is PromptLinkResult.Ok -> when (val link = result.link) {
                is NewThreadLink.New -> PromptLinkParse.NewThread(
                    prompt = SanitizedPrompt(link.prompt.text, link.prompt.hiddenCharacters),
                    repository = link.repository?.fullName,
                    provider = link.provider,
                    model = link.model,
                )
                is NewThreadLink.PullRequest -> PromptLinkParse.PullRequest(
                    pullRequest = PullRequestRef(link.repository.owner, link.repository.name, link.number),
                    prompt = link.prompt?.let { SanitizedPrompt(it.text, it.hiddenCharacters) },
                )
            }
        }

    /**
     * Parses `?prompt=` on an existing thread link.
     * RN `parseThreadLinkPrompt` (packages/shared/src/promptLinks.ts:158-160).
     */
    fun parseThreadLinkPrompt(query: Map<String, String>): ThreadPromptParse {
        val raw = query["prompt"] ?: return ThreadPromptParse.Ready(null)
        if (raw.length > PROMPT_LINK_MAX_PROMPT_LENGTH) {
            return ThreadPromptParse.Refused(
                "This prompt is longer than 8,000 characters, so GOAT did not open it.",
            )
        }
        val prompt = sanitizePrompt(raw)
        if (prompt.text.isEmpty() && prompt.removedHiddenCount > 0) {
            return ThreadPromptParse.Refused(
                "This prompt had only hidden characters, so it may be malicious. GOAT did not open it.",
            )
        }
        return ThreadPromptParse.Ready(prompt.takeIf { it.text.isNotEmpty() })
    }

    /** Query-string overload of [parseThreadLinkPrompt]. */
    fun parseThreadLinkPrompt(search: String): ThreadPromptParse =
        parseThreadLinkPrompt(parseQuery(search.removePrefix("?")))

    /**
     * Strips prompt-link params from a query string, keeping all other params intact.
     * RN `withoutPromptLinkParams` (packages/shared/src/promptLinks.ts:162-167).
     */
    fun withoutPromptLinkParams(search: String): String {
        val raw = search.removePrefix("?")
        if (raw.isEmpty()) return ""
        val kept = mutableListOf<String>()
        for (part in raw.split('&')) {
            if (part.isEmpty()) continue
            val split = part.indexOf('=')
            val key = decode(if (split < 0) part else part.substring(0, split))
            if (key in PROMPT_LINK_PARAM_KEYS) continue
            val value = decode(if (split < 0) "" else part.substring(split + 1))
            kept += "${encode(key)}=${encode(value)}"
        }
        return if (kept.isEmpty()) "" else "?${kept.joinToString("&")}"
    }

    /** Map overload of [withoutPromptLinkParams]. */
    fun withoutPromptLinkParams(params: Map<String, String>): Map<String, String> =
        params.filterKeys { it !in PROMPT_LINK_PARAM_KEYS }

    /**
     * Builds a shareable new-thread link. Without [origin], returns a `goat2://new?...` deep link.
     * RN `buildNewThreadLink` (packages/shared/src/promptLinks.ts:169-187).
     */
    fun buildNewThreadLink(
        prompt: String,
        repository: PromptLinkRepository? = null,
        provider: String? = null,
        model: String? = null,
        origin: String? = null,
    ): String {
        val params = ArrayList<Pair<String, String>>(4)
        params += "prompt" to prompt
        if (repository != null) params += "repo" to repository.fullName
        if (!provider.isNullOrEmpty()) params += "provider" to provider
        if (!provider.isNullOrEmpty() && !model.isNullOrEmpty()) params += "model" to model
        val search = "?" + params.joinToString("&") { (k, v) -> "${encode(k)}=${encode(v)}" }
        return if (origin == null) {
            promptLinkDeepLink("/new$search", PRODUCTION_SCHEME)
        } else {
            "${origin.trimEnd('/')}/new$search"
        }
    }

    /**
     * Converts an in-app path (`/new?...` or `/env/thread?...`) to an app-scheme deep link.
     * RN `promptLinkDeepLink` (packages/shared/src/promptLinks.ts:213-217).
     */
    fun promptLinkDeepLink(appPath: String, scheme: String = PRODUCTION_SCHEME): String {
        val queryIndex = appPath.indexOf('?')
        val path = if (queryIndex < 0) appPath else appPath.substring(0, queryIndex)
        val search = if (queryIndex < 0) "" else appPath.substring(queryIndex)
        val host = if (path == "/new") "new" else "threads$path"
        return "$scheme://$host$search"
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
        return when (val read = parseThreadLinkPrompt(app.query)) {
            is ThreadPromptParse.Refused -> PromptLinkParse.Refused("Could not open link", read.message)
            is ThreadPromptParse.Ready -> read.prompt?.let { prompt ->
                PromptLinkParse.ThreadPrompt(thread.groupValues[1], thread.groupValues[2], prompt)
            }
        }
    }

    /** RN `linkedThreadDraftAction` (apps/mobile/src/features/prompt-links/prompt-link-model.ts:44-47). */
    fun linkedDraftAction(currentDraft: String, prompt: String): LinkedDraftAction = when {
        currentDraft.trim().isEmpty() -> LinkedDraftAction.FILL
        currentDraft == prompt -> LinkedDraftAction.KEEP
        else -> LinkedDraftAction.ASK
    }

    /** Delegates to A9 `promptLinkNotice` (features/newtask/NewTaskPromptLink.kt:148-159). */
    fun promptNotice(
        prompt: SanitizedPrompt,
        modelUnavailable: Boolean = false,
        pullRequestUnavailable: Int? = null,
    ): String = promptLinkNotice(
        hiddenCharacters = prompt.removedHiddenCount,
        modelUnavailable = modelUnavailable,
        pullRequestUnavailable = pullRequestUnavailable,
    )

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

    internal fun parseQuery(raw: String?): Map<String, String> {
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

    private fun encode(value: String): String = URLEncoder.encode(value, "UTF-8")
}
