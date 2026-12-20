package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.newtask.LinkedDraftRequest
import si.goat.mobile.features.threads.newtask.LinkedPrompt
import si.goat.mobile.features.threads.newtask.PromptLinkRepository
import si.goat.mobile.features.threads.newtask.PromptLinkResolution
import si.goat.mobile.features.threads.newtask.findCachedPullRequestThread
import si.goat.mobile.features.threads.newtask.promptLinkCloneNotice
import si.goat.mobile.features.threads.newtask.resolvePromptLink

/** Pass 6 N7-210 (lane A9's part): listed threads are checked before host lookups, and Clone explains the prompt. */
class NewTaskCachedPullRequestLinkTest {
    private fun thread(id: String, url: String?, updated: Long, archived: Boolean = false) = ThreadSummary(
        id = id, title = id, projectName = "goat", environmentName = "Mac", updatedRelativeLabel = "now",
        pullRequestUrl = url, environmentId = "mac", updatedEpochMs = updated, isArchived = archived,
    )

    @Test
    fun aListedThreadOfThePullRequestOpensWithoutAnyProject() {
        val threads = listOf(
            thread("old", "https://github.com/goat-si/goat/pull/7001", 1),
            thread("new", "https://github.com/Goat-SI/goat/pull/7001/", 3),
            thread("archived", "https://github.com/goat-si/goat/pull/7001", 9, archived = true),
            thread("other", "https://github.com/goat-si/goat/pull/7002", 5),
        )
        val resolution = resolvePromptLink(mapOf("pr" to "goat-si/goat#7001", "prompt" to "Review it"), NewTaskCatalog(attached = true), threads)
        val cached = resolution as PromptLinkResolution.OpenCachedThread
        assertEquals(GoatThreadRef("mac", "new"), cached.thread)
        assertEquals("Review it", cached.prompt?.text)
        // A plain link never opens a thread, and no listed thread leaves the host lookups to decide.
        assertNull(findCachedPullRequestThread(threads, PromptLinkRepository("goat-si", "goat"), 7003))
    }

    @Test
    fun cloneSaysWhereThePromptGoes() {
        val prompt = LinkedPrompt("Fix it", hiddenCharacters = 0)
        assertEquals(
            "This prompt came from a link. Read it before you send.\n\nThe prompt opens in a new task once the clone starts.",
            promptLinkCloneNotice(LinkedDraftRequest(prompt, provider = null, model = null, pullRequestNumber = null)),
        )
        assertEquals(
            "This prompt came from a link. Read it before you send.\n\nOpen the link again after the clone to get the prompt.",
            promptLinkCloneNotice(LinkedDraftRequest(prompt, provider = null, model = null, pullRequestNumber = 12)),
        )
        assertNull(promptLinkCloneNotice(LinkedDraftRequest(null, null, null, 12)))
    }
}
