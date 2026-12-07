use super::fork_worktree_options;
use crate::api::ForkWorkspace;

#[test]
fn maps_workspace_options() {
    assert!(fork_worktree_options(None).is_none());
    assert!(fork_worktree_options(Some(ForkWorkspace::Current)).is_none());
    for (input, expected) in [(None, true), (Some(true), true), (Some(false), false)] {
        let options = fork_worktree_options(Some(ForkWorkspace::Worktree {
            include_uncommitted: input,
        }))
        .unwrap();
        assert_eq!(options.include_uncommitted, expected);
    }
}
