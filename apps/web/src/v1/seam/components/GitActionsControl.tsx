// GOAT 2 seam (lane F, docs/PROVENANCE.md bridge table): v1 components/GitActionsControl.tsx @916b5ccc1b2 (commit,
// push, pull request actions in the thread details card). GOAT 2's host has no git action commands yet (Part 5 worktrees,
// lane P5-W), so the card shows no git actions row; v1 ThreadDetailsPanel.tsx:236 only mounts it for a git folder anyway.
export default function GitActionsControl(_props: Record<string, unknown>): null {
  return null;
}
