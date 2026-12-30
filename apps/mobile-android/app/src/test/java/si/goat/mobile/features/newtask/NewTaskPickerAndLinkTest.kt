package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.newtask.LinkedPrompt
import si.goat.mobile.features.threads.newtask.NewThreadLink
import si.goat.mobile.features.threads.newtask.PromptLinkRepository
import si.goat.mobile.features.threads.newtask.PromptLinkResolution
import si.goat.mobile.features.threads.newtask.PromptLinkResult
import si.goat.mobile.features.threads.newtask.buildProjectPickerRows
import si.goat.mobile.features.threads.newtask.displayWorkspacePath
import si.goat.mobile.features.threads.newtask.managedWorktreeSourceFolder
import si.goat.mobile.features.threads.newtask.noProjectStartLocation
import si.goat.mobile.features.threads.newtask.parseNewThreadLink
import si.goat.mobile.features.threads.newtask.promptLinkNotice
import si.goat.mobile.features.threads.newtask.resolvePromptLink
import si.goat.mobile.features.threads.newtask.sanitizeLinkedPrompt

/** Project rows of managed worktrees, notices about linked prompts, and safe parsing and resolving of new thread links. */
class NewTaskPickerAndLinkTest {
    private val labels = mapOf("mac" to "Mac", "linux" to "Linux")

    private fun project(env: String, id: String, root: String, repo: String? = null, scope: String = "$env:$id") =
        NewTaskProject(env, id, id, root, scopeKey = scope, repositoryKey = repo)

    @Test
    fun oneMachineRowsShowTheMachineAndTheHomeRelativeFolder() {
        val rows = buildProjectPickerRows(listOf(listOf(project("mac", "docs", "/Users/a/src/docs/"))), labels)
        assertEquals("Mac · ~/src/docs", rows.single().subtitle)
        assertEquals("~/x", displayWorkspacePath("C:\\Users\\a\\x"))
    }

    @Test
    fun managedWorktreesJoinTheirProjectAndUnknownOnesAreNotOffered() {
        val rows = buildProjectPickerRows(
            listOf(
                listOf(project("mac", "goat", "/Users/a/goat")),
                listOf(project("mac", "wt", "/Users/a/.goat2/worktrees/goat/fix-relay")),
                listOf(project("mac", "orphan", "/Users/a/.goat2/worktrees/unknown/x")),
            ),
            labels,
        )
        assertEquals(listOf("goat"), rows.map { it.title })
        assertEquals("goat", managedWorktreeSourceFolder("/Users/a/.goat2/worktrees/goat/fix-relay"))
        assertNull(managedWorktreeSourceFolder("/Users/a/worktrees/goat/fix-relay"))
    }

    @Test
    fun linkedPromptsLoseHiddenCharactersButKeepEmojiJoiners() {
        val family = "\uD83D\uDC68\u200D\uD83D\uDC69"
        val prompt = sanitizeLinkedPrompt(" Fix\u200B the\r\nbug \uDB40\uDC41$family\u200D ")
        assertEquals("Fix the\nbug $family", prompt.text)
        assertEquals(3, prompt.hiddenCharacters)
    }

    @Test
    fun newThreadLinksRefuseWhatGoatCannotRead() {
        assertEquals(PromptLinkResult.Error("This link has no prompt."), parseNewThreadLink(mapOf("repo" to "a/b")))
        assertEquals(PromptLinkResult.Error("This link names a repository GOAT cannot read."), parseNewThreadLink(mapOf("prompt" to "x", "repo" to "a b")))
        assertEquals(PromptLinkResult.Error("This link names a pull request GOAT cannot read."), parseNewThreadLink(mapOf("pr" to "nope")))
        assertEquals(
            PromptLinkResult.Error("This prompt had only hidden characters, so it may be malicious. GOAT did not open it."),
            parseNewThreadLink(mapOf("prompt" to "\u200B\u200B")),
        )
        assertTrue(parseNewThreadLink(mapOf("prompt" to "x".repeat(8_001))) is PromptLinkResult.Error)
    }

    @Test
    fun newThreadLinksReadRepositoriesPullRequestsAndModels() {
        val link = (parseNewThreadLink(mapOf("prompt" to "Hi", "repo" to "https://github.com/goat-si/goat.git", "provider" to " OpenAI ", "model" to "gpt")) as PromptLinkResult.Ok).link
        assertEquals(NewThreadLink.New(LinkedPrompt("Hi", 0), PromptLinkRepository("goat-si", "goat"), "openai", "gpt"), link)
        val pr = (parseNewThreadLink(mapOf("pr" to "goat-si/goat#42")) as PromptLinkResult.Ok).link
        assertEquals(NewThreadLink.PullRequest(PromptLinkRepository("goat-si", "goat"), 42, null), pr)
    }

    @Test
    fun noticesExplainTheLinkTheModelAndThePullRequest() {
        assertEquals("This prompt came from a link. Read it before you send.", promptLinkNotice(0))
        assertEquals(
            "This prompt had hidden characters, it may be malicious. They were removed. Read it before you send.\n\n" +
                "The requested model is not available, so your default is used.\n\n" +
                "Pull request #7 could not be loaded, so this task starts from your default branch.",
            promptLinkNotice(2, modelUnavailable = true, pullRequestUnavailable = 7),
        )
    }

    private val linkCatalog = NewTaskCatalog(
        attached = true,
        hasConnections = true,
        hasLoadedProjects = true,
        environments = listOf(
            NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED),
            NewTaskEnvironment("linux", "Linux", NewTaskConnectionPhase.CONNECTED),
        ),
        projects = listOf(
            project("mac", "goat", "/Users/a/goat", repo = "github.com/goat-si/goat"),
            project("linux", "goat", "/home/a/goat", repo = "github.com/goat-si/goat"),
        ),
        threadProjects = mapOf("t2" to NewTaskProjectRef("linux", "goat")),
    )
    private val threads = listOf(
        ThreadSummary("t1", "a", "", "", "", environmentId = "mac", updatedEpochMs = 1),
        ThreadSummary("t2", "b", "", "", "", environmentId = "linux", updatedEpochMs = 2),
    )

    @Test
    fun aLinkedRepositoryOpensTheMostRecentlyUsedCopyAndAMissingOneAsks() {
        val found = resolvePromptLink(mapOf("prompt" to "Hi", "repo" to "goat-si/goat"), linkCatalog, threads) as PromptLinkResolution.OpenDraft
        assertEquals(NewTaskProjectRef("linux", "goat"), found.project.ref)
        assertEquals("Hi", found.request.prompt?.text)
        val missing = resolvePromptLink(mapOf("prompt" to "Hi", "repo" to "goat-si/pen"), linkCatalog, threads)
        assertEquals(PromptLinkRepository("goat-si", "pen"), (missing as PromptLinkResolution.MissingRepository).repository)
        val pr = resolvePromptLink(mapOf("pr" to "goat-si/goat/9"), linkCatalog, threads) as PromptLinkResolution.OpenDraft
        assertEquals("PR #9", pr.title)
        assertEquals(9, pr.request.pullRequestNumber)
    }

    @Test
    fun aLinkWithoutARepositoryStartsWithNoProjectOnTheMostRecentMachine() {
        val draft = resolvePromptLink(mapOf("prompt" to "Hi"), linkCatalog, threads) as PromptLinkResolution.OpenDraft
        assertEquals(noProjectStartLocation("linux"), draft.project)
        assertEquals(PromptLinkResolution.NoProjectUnavailable, resolvePromptLink(mapOf("prompt" to "Hi"), NewTaskCatalog.NotAttached, threads))
        assertTrue(resolvePromptLink(mapOf("prompt" to ""), linkCatalog, threads) is PromptLinkResolution.Refused)
    }
}
