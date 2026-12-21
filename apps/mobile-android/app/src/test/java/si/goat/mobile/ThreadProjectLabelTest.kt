package si.goat.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardMetadata
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.ThreadProjectLabel
import si.goat.mobile.features.threads.list.extractFolderName
import si.goat.mobile.features.threads.newtask.managedWorktreeSourceFolder

class ThreadProjectLabelTest {
    private val uuid = "0b9a3f1e-7c2d-4e8a-9f10-2b3c4d5e6f70"

    @Test
    fun folderLabelStripsManagedBareRepoCacheSuffixWithoutFalsePositives() {
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"))
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "goat--daba010135ed.git"))
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"))
        assertEquals("goat", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b"))
        assertEquals("my--repo", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/worktrees/my--repo--0123456789ab.git/lane-135dd0628862eb6b"))
        assertEquals("goat", ThreadProjectLabel.folderLabel(null, "goat--daba010135ed.git"))
        assertEquals("Custom GOAT", ThreadProjectLabel.folderLabel("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git", "Custom GOAT"))
        assertNull(ThreadProjectLabel.folderLabel("/Users/j/$uuid"))
        assertNull(ThreadProjectLabel.folderLabel("C:"))

        // Non-matching normal folder names must never be altered.
        assertEquals("my--project", ThreadProjectLabel.folderLabel("/Users/j/dev/my--project"))
        assertEquals("foo--1234567890a.git", ThreadProjectLabel.folderLabel("/Users/j/dev/foo--1234567890a.git"))
        assertEquals("foo--1234567890abc.git", ThreadProjectLabel.folderLabel("/Users/j/dev/foo--1234567890abc.git"))
        assertEquals("foo-daba010135ed.git", ThreadProjectLabel.folderLabel("/Users/j/dev/foo-daba010135ed.git"))
        assertEquals("--daba010135ed.git", ThreadProjectLabel.folderLabel("/Users/j/dev/--daba010135ed.git"))
        assertEquals("feature", ThreadProjectLabel.folderLabel("/srv/worktrees/goat/feature"))

        assertEquals("goat", extractFolderName("/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"))
        assertEquals("goat", extractFolderName("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"))
        assertEquals("goat", managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b"))
        assertEquals("goat", managedWorktreeSourceFolder("/home/ubuntu/.goat2/worktrees/goat--daba010135ed/lane-135dd0628862eb6b"))
    }

    @Test
    fun liveCardParserAndMetadataRenderCleanRepoLabelForBareBootstrapThread() {
        val cardJson = JSONObject(
            """
            {
              "id": "thr-bare",
              "kind": "user",
              "title": "Bare bootstrap lane",
              "projectId": null,
              "status": "idle",
              "effectiveCwd": "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b",
              "workspace": {
                "mode": "worktree",
                "root": "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git",
                "worktreePath": "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b",
                "branch": "fix/bare-repo"
              },
              "checkout": {
                "mainRoot": "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git"
              },
              "updatedAt": "2026-12-21T09:00:00Z"
            }
            """.trimIndent(),
        )
        val parsed = LiveThreadCardParser.parseThreadCard(
            environmentId = "env-linux",
            defaultEnvName = "cc-13",
            projectNames = emptyMap(),
            obj = cardJson,
            nowMs = 1_797_844_000_000L,
        )!!
        assertEquals("goat", parsed.first.projectName)

        val meta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
            transportEnvironmentId = "env-linux",
            scopedId = "env-linux::thr-bare",
            cardEnvId = "env-linux",
            projectNames = emptyMap(),
            projectRootsById = emptyMap(),
            obj = cardJson,
            nowMs = 1_797_844_000_000L,
        )
        assertEquals("goat", extractFolderName(meta.projectWorkspaceRoot))
    }
}
