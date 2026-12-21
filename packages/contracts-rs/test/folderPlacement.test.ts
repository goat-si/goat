import assert from "node:assert/strict";
import test from "node:test";
import {
  cardProjectLabel,
  folderPlacementOf,
  projectDisplayTitle,
  projectFolderLabel,
  stripManagedBareRepoSuffix,
  type FolderPlacementCard,
} from "../src/folderPlacement.ts";

test("stripManagedBareRepoSuffix matches GOAT managed bare-repo cache names without false positives", () => {
  assert.equal(stripManagedBareRepoSuffix("goat--daba010135ed.git"), "goat");
  assert.equal(stripManagedBareRepoSuffix("goat--daba010135ed"), "goat");
  assert.equal(stripManagedBareRepoSuffix("my--repo--0123456789ab.git"), "my--repo");
  assert.equal(stripManagedBareRepoSuffix("goat--DABA010135ED.GIT"), "goat");

  // Non-matching normal names remain untouched.
  assert.equal(stripManagedBareRepoSuffix("goat"), "goat");
  assert.equal(stripManagedBareRepoSuffix("my--project"), "my--project");
  assert.equal(stripManagedBareRepoSuffix("foo--1234567890a.git"), "foo--1234567890a.git");
  assert.equal(stripManagedBareRepoSuffix("foo--1234567890abc.git"), "foo--1234567890abc.git");
  assert.equal(stripManagedBareRepoSuffix("foo-daba010135ed.git"), "foo-daba010135ed.git");
  assert.equal(stripManagedBareRepoSuffix("--daba010135ed.git"), "--daba010135ed.git");
  assert.equal(stripManagedBareRepoSuffix("goat.git"), "goat.git");
});

test("projectFolderLabel, projectDisplayTitle, cardProjectLabel, and folderPlacementOf strip bare-repo suffixes for display only", () => {
  const bareRoot = "/home/ubuntu/.goat2/repos/github.com/goat-si/goat--daba010135ed.git";
  const wtWithGit = "/home/ubuntu/.goat2/worktrees/goat--daba010135ed.git/lane-135dd0628862eb6b";
  const wtWithoutGit = "/home/ubuntu/.goat2/worktrees/goat--daba010135ed/fix-bare-repo-bootstrap-135dd0628862eb6b";

  assert.equal(projectFolderLabel(bareRoot), "goat");
  assert.equal(projectFolderLabel(bareRoot, "goat--daba010135ed.git"), "goat");
  assert.equal(projectFolderLabel(wtWithGit), "goat");
  assert.equal(projectFolderLabel(wtWithoutGit), "goat");
  assert.equal(projectFolderLabel(wtWithoutGit, "goat--daba010135ed.git"), "goat");
  assert.equal(projectFolderLabel(null, "goat--daba010135ed.git"), "goat");
  assert.equal(projectFolderLabel(bareRoot, "Custom GOAT"), "Custom GOAT");
  assert.equal(projectFolderLabel("/srv/worktrees/goat/feature"), "feature");
  assert.equal(projectFolderLabel("/Users/j/dev/my--project"), "my--project");

  assert.equal(projectDisplayTitle({ title: "goat--daba010135ed.git", workspaceRoot: bareRoot }), "goat");
  assert.equal(projectDisplayTitle({ title: "Custom GOAT", workspaceRoot: bareRoot }), "Custom GOAT");

  const card: FolderPlacementCard = {
    projectId: null,
    engine: { cwd: bareRoot },
    workspace: { root: bareRoot, worktreePath: wtWithoutGit },
    repositoryKey: "github.com/goat-si/goat",
    checkout: { mainRoot: bareRoot },
  };
  assert.equal(cardProjectLabel(card), "goat");
  assert.equal(cardProjectLabel(card, "goat--daba010135ed.git"), "goat");
  assert.deepEqual(folderPlacementOf(card), {
    kind: "checkout",
    root: bareRoot,
    title: "goat",
    exact: true,
  });
});
