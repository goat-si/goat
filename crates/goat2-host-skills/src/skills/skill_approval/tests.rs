//! Skill approval gate: classifier, auto-allow refusal, first-reply-wins CAS and confined apply.

use std::fs;
use std::path::Path;
use std::sync::{Arc, Barrier};

use goat2_contracts::{
    SKILL_ABSENT_BASE_SHA256, SkillApprovalCommitOutcome, SkillApprovalDecision,
    SkillApprovalReply, SkillApprovalResolutionStatus, SkillApprovalScope, SkillDiffLineKind,
    SkillModificationProposal, SkillMutationOperation as Op,
};

use super::*;

const NOW: &str = "2026-12-13T00:00:00Z";

fn gate(root: &Path) -> SkillApprovalGate {
    SkillApprovalGate::new(SkillApprovalRoots {
        workspace: Some(root.to_path_buf()),
        ..Default::default()
    })
}

fn request(
    op: Op,
    target: &str,
    previous: Option<&str>,
    content: Option<&[u8]>,
) -> SkillMutationRequest {
    SkillMutationRequest {
        scope: SkillApprovalScope::Workspace,
        operation: op,
        target_path: target.to_owned(),
        previous_path: previous.map(str::to_owned),
        content: content.map(<[u8]>::to_vec),
        reason: None,
    }
}

fn reply(
    proposal: &SkillModificationProposal,
    decision: SkillApprovalDecision,
) -> SkillApprovalReply {
    SkillApprovalReply {
        proposal_id: proposal.proposal_id.clone(),
        decision_token: proposal.decision_token.clone(),
        base_content_sha256: proposal.base_content_sha256.clone(),
        decision,
        actor: "user:test".to_owned(),
        comment: None,
    }
}

fn write(root: &Path, rel: &str, content: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn tombstone(outcome: &SkillApprovalCommitOutcome) -> &SkillApprovalTombstone {
    match outcome {
        SkillApprovalCommitOutcome::Committed { tombstone }
        | SkillApprovalCommitOutcome::AlreadyResolved { tombstone }
        | SkillApprovalCommitOutcome::AbortedBaseDrift { tombstone, .. }
        | SkillApprovalCommitOutcome::ApplyFailed { tombstone, .. } => tombstone,
    }
}

#[test]
fn classifier_protects_skill_files_across_case_separators_and_aliases() {
    for path in [
        "skills/demo/SKILL.md",
        "skills/demo/skill.MD",
        ".agents\\skills\\demo\\Skill.md",
        "C:\\Users\\a\\.agents\\skills\\x\\SKILL.md",
        "\\\\?\\C:\\repo\\SKILL.md",
        "/home/a/S\u{212A}ILL.md",
        "/home/a/\u{17F}KILL.md",
    ] {
        assert_eq!(
            classify_skill_path(path, Op::Modify),
            SkillPathClass::SkillDefinition,
            "{path}"
        );
    }
    for path in [
        "skills/demo/scripts/run.sh",
        "SKILLS/demo/Assets/logo.png",
        "a/skills/x/references",
        ".codex\\skills\\x\\REFERENCES\\api.md",
    ] {
        assert_eq!(
            classify_skill_path(path, Op::Modify),
            SkillPathClass::SkillResource,
            "{path}"
        );
    }
    for path in [
        "skills/demo/SKILL.md:hidden",
        "skills/demo/../../etc/passwd",
        "skills/demo/SKILL.md.",
        "skills/demo/SKILL.md ",
        "skills/demo/SKILL~1.MD",
        "notes/\u{7}bell.md",
    ] {
        assert_eq!(
            classify_skill_path(path, Op::Modify),
            SkillPathClass::Unclassifiable,
            "{path}"
        );
        assert!(classify_skill_path(path, Op::Modify).is_protected());
    }
    assert_eq!(
        classify_skill_path("repo/.agents/skills/demo", Op::Delete),
        SkillPathClass::SkillFolder
    );
    assert_eq!(
        classify_skill_path("repo/.agents/skills", Op::Rename),
        SkillPathClass::SkillFolder
    );
    for path in [
        "src/main.rs",
        "docs/skills.md",
        "skills-guide/scripts/x.sh",
        "scripts/build.sh",
        "repo/.agents/skills/demo/notes.md",
    ] {
        assert_eq!(
            classify_skill_path(path, Op::Modify),
            SkillPathClass::Unprotected,
            "{path}"
        );
    }
}

#[test]
fn auto_allow_never_applies_to_skill_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "skills/demo/SKILL.md", b"# demo\n");
    write(root, "src/main.rs", b"fn main() {}\n");
    assert!(!auto_allow_permitted(
        &root.join("skills/demo/SKILL.md"),
        Op::Modify,
        true
    ));
    assert!(!auto_allow_permitted(
        &root.join("skills/demo/scripts/new.sh"),
        Op::Create,
        true
    ));
    assert!(auto_allow_permitted(
        &root.join("src/main.rs"),
        Op::Modify,
        true
    ));
    assert!(!auto_allow_permitted(
        &root.join("src/main.rs"),
        Op::Modify,
        false
    ));
    // Deleting or moving a folder that holds skills needs the card too.
    assert!(!auto_allow_permitted(root, Op::Delete, true));
    assert!(auto_allow_permitted(&root.join("src"), Op::Delete, true));
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(root.join("skills/demo/SKILL.md"), root.join("notes.md")).unwrap();
        assert!(!auto_allow_permitted(
            &root.join("notes.md"),
            Op::Modify,
            true
        ));
        symlink(root.join("skills/other/SKILL.md"), root.join("ghost.md")).unwrap();
        symlink(root.join("ghost.md"), root.join("hop.md")).unwrap();
        assert!(!auto_allow_permitted(
            &root.join("ghost.md"),
            Op::Create,
            true
        ));
        assert!(!auto_allow_permitted(
            &root.join("hop.md"),
            Op::Create,
            true
        ));
    }
}

#[test]
fn approve_once_applies_the_bound_bytes_and_later_replies_get_the_tombstone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "skills/demo/SKILL.md", b"a\nb\nc\n");
    let gate = gate(root);
    let proposal = gate
        .propose(request(
            Op::Modify,
            "skills/demo/SKILL.md",
            None,
            Some(b"a\nB\nc\n"),
        ))
        .unwrap();
    assert_eq!(proposal.base_content_sha256, sha256_hex(b"a\nb\nc\n"));
    assert!(proposal.always_allow_forbidden);
    assert!(!format!("{proposal:?}").contains(&proposal.decision_token));
    let hunk = &proposal.unified_hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_count,
            hunk.new_start,
            hunk.new_count
        ),
        (1, 3, 1, 3)
    );
    let kinds: Vec<_> = hunk
        .lines
        .iter()
        .map(|l| (l.kind, l.text.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            (SkillDiffLineKind::Context, "a"),
            (SkillDiffLineKind::Deletion, "b"),
            (SkillDiffLineKind::Addition, "B"),
            (SkillDiffLineKind::Context, "c"),
        ]
    );

    // A wrong token or base never consumes the proposal.
    let mut wrong_token = reply(&proposal, SkillApprovalDecision::ApproveOnce);
    wrong_token.decision_token = "f".repeat(64);
    assert_eq!(
        gate.reply(&wrong_token, NOW),
        Err(SkillApprovalError::TokenMismatch)
    );
    let mut wrong_base = reply(&proposal, SkillApprovalDecision::ApproveOnce);
    wrong_base.base_content_sha256 = "b".repeat(64);
    assert_eq!(
        gate.reply(&wrong_base, NOW),
        Err(SkillApprovalError::BaseMismatch)
    );
    assert_eq!(gate.pending_count(), 1);

    let won = gate
        .reply(&reply(&proposal, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    let SkillApprovalCommitOutcome::Committed {
        tombstone: won_tombstone,
    } = &won
    else {
        panic!("expected Committed, got {won:?}");
    };
    assert_eq!(
        won_tombstone.status,
        SkillApprovalResolutionStatus::ApprovedAndApplied
    );
    assert_eq!(
        won_tombstone.applied_content_sha256.as_deref(),
        Some(sha256_hex(b"a\nB\nc\n").as_str())
    );
    assert_eq!(
        fs::read(root.join("skills/demo/SKILL.md")).unwrap(),
        b"a\nB\nc\n"
    );
    assert!(
        !serde_json::to_string(&won)
            .unwrap()
            .contains(&proposal.decision_token)
    );

    let late = gate
        .reply(&reply(&proposal, SkillApprovalDecision::Reject), NOW)
        .unwrap();
    assert_eq!(
        late,
        SkillApprovalCommitOutcome::AlreadyResolved {
            tombstone: won_tombstone.clone()
        }
    );
    assert_eq!(
        fs::read(root.join("skills/demo/SKILL.md")).unwrap(),
        b"a\nB\nc\n"
    );
    assert_eq!(
        gate.reply(&wrong_token, NOW),
        Err(SkillApprovalError::TokenMismatch)
    );
    assert_eq!(gate.pending_count(), 0);
}

#[test]
fn approval_aborts_without_writing_when_the_file_drifted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "skills/demo/SKILL.md", b"original\n");
    let gate = gate(root);
    let proposal = gate
        .propose(request(
            Op::Modify,
            "skills/demo/SKILL.md",
            None,
            Some(b"proposed\n"),
        ))
        .unwrap();
    write(root, "skills/demo/SKILL.md", b"edited elsewhere\n");
    let outcome = gate
        .reply(&reply(&proposal, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert_eq!(
        outcome,
        SkillApprovalCommitOutcome::AbortedBaseDrift {
            tombstone: tombstone(&outcome).clone(),
            expected_sha256: sha256_hex(b"original\n"),
            actual_sha256: Some(sha256_hex(b"edited elsewhere\n")),
        }
    );
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::AbortedBaseDrift
    );
    assert_eq!(
        fs::read(root.join("skills/demo/SKILL.md")).unwrap(),
        b"edited elsewhere\n"
    );
    let late = gate
        .reply(&reply(&proposal, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert!(matches!(
        late,
        SkillApprovalCommitOutcome::AlreadyResolved { .. }
    ));
}

#[test]
fn create_and_rename_never_clobber_a_file_that_appeared() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let gate = gate(root);

    let create = gate
        .propose(request(
            Op::Create,
            "skills/new/SKILL.md",
            None,
            Some(b"mine\n"),
        ))
        .unwrap();
    assert_eq!(create.base_content_sha256, SKILL_ABSENT_BASE_SHA256);
    write(root, "skills/new/SKILL.md", b"theirs\n");
    let outcome = gate
        .reply(&reply(&create, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::AbortedBaseDrift
    );
    assert_eq!(
        fs::read(root.join("skills/new/SKILL.md")).unwrap(),
        b"theirs\n"
    );

    write(root, "skills/demo/draft.md", b"draft\n");
    let rename = gate
        .propose(request(
            Op::Rename,
            "skills/demo/SKILL.md",
            Some("skills/demo/draft.md"),
            None,
        ))
        .unwrap();
    assert!(rename.unified_hunks.is_empty());
    write(root, "skills/demo/SKILL.md", b"theirs\n");
    let outcome = gate
        .reply(&reply(&rename, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::AbortedBaseDrift
    );
    assert_eq!(
        fs::read(root.join("skills/demo/SKILL.md")).unwrap(),
        b"theirs\n"
    );
    assert_eq!(
        fs::read(root.join("skills/demo/draft.md")).unwrap(),
        b"draft\n"
    );

    // Without interference both apply, creating missing folders.
    let create = gate
        .propose(request(
            Op::Create,
            "skills/fresh/scripts/run.sh",
            None,
            Some(b"echo hi\n"),
        ))
        .unwrap();
    let outcome = gate
        .reply(&reply(&create, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::ApprovedAndApplied
    );
    assert_eq!(
        fs::read(root.join("skills/fresh/scripts/run.sh")).unwrap(),
        b"echo hi\n"
    );
    let rename = gate
        .propose(request(
            Op::Rename,
            "skills/moved/SKILL.md",
            Some("skills/demo/draft.md"),
            None,
        ))
        .unwrap();
    let outcome = gate
        .reply(&reply(&rename, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::ApprovedAndApplied
    );
    assert!(!root.join("skills/demo/draft.md").exists());
    assert_eq!(
        fs::read(root.join("skills/moved/SKILL.md")).unwrap(),
        b"draft\n"
    );
}

#[test]
fn create_refuses_an_existing_target_and_a_dangling_link() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "skills/demo/SKILL.md", b"x\n");
    let gate = gate(root);
    assert_eq!(
        gate.propose(request(
            Op::Create,
            "skills/demo/SKILL.md",
            None,
            Some(b"y\n")
        ))
        .unwrap_err(),
        SkillApprovalError::TargetExists("skills/demo/SKILL.md".into())
    );
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("pwned"),
            root.join("skills/demo/link.md"),
        )
        .unwrap();
        assert_eq!(
            gate.propose(request(
                Op::Create,
                "skills/demo/link.md",
                None,
                Some(b"y\n")
            ))
            .unwrap_err(),
            SkillApprovalError::TargetExists("skills/demo/link.md".into())
        );
        assert!(!outside.path().join("pwned").exists());
    }
    assert_eq!(gate.pending_count(), 0);
}

#[cfg(unix)]
#[test]
fn symlinked_folders_are_refused_at_propose_and_at_apply() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("skills/demo")).unwrap();
    symlink(outside.path(), root.join("skills/demo/scripts")).unwrap();
    let gate = gate(root);
    assert!(matches!(
        gate.propose(request(
            Op::Create,
            "skills/demo/scripts/evil.sh",
            None,
            Some(b"x")
        )),
        Err(SkillApprovalError::UnsafePath(_))
    ));

    // The folder is missing at propose time and a link takes its place before the approval.
    let proposal = gate
        .propose(request(
            Op::Create,
            "skills/later/scripts/run.sh",
            None,
            Some(b"x"),
        ))
        .unwrap();
    symlink(outside.path(), root.join("skills/later")).unwrap();
    let outcome = gate
        .reply(&reply(&proposal, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert!(
        matches!(outcome, SkillApprovalCommitOutcome::ApplyFailed { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::ApplyFailed
    );
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn reject_keeps_the_file_and_delete_removes_only_the_approved_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "skills/demo/references/api.md", b"one\ntwo\n");
    let gate = gate(root);
    let proposal = gate
        .propose(request(
            Op::Delete,
            "skills/demo/references/api.md",
            None,
            None,
        ))
        .unwrap();
    let kinds: Vec<_> = proposal.unified_hunks[0]
        .lines
        .iter()
        .map(|l| l.kind)
        .collect();
    assert_eq!(
        kinds,
        [SkillDiffLineKind::Deletion, SkillDiffLineKind::Deletion]
    );
    let outcome = gate
        .reply(&reply(&proposal, SkillApprovalDecision::Reject), NOW)
        .unwrap();
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::Rejected
    );
    assert!(root.join("skills/demo/references/api.md").exists());

    let proposal = gate
        .propose(request(
            Op::Delete,
            "skills/demo/references/api.md",
            None,
            None,
        ))
        .unwrap();
    let outcome = gate
        .reply(&reply(&proposal, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert_eq!(
        tombstone(&outcome).status,
        SkillApprovalResolutionStatus::ApprovedAndApplied
    );
    assert_eq!(tombstone(&outcome).applied_content_sha256, None);
    assert!(!root.join("skills/demo/references/api.md").exists());
}

#[test]
fn concurrent_replies_resolve_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "skills/demo/SKILL.md", b"old\n");
    let gate = Arc::new(gate(root));
    let proposal = gate
        .propose(request(
            Op::Modify,
            "skills/demo/SKILL.md",
            None,
            Some(b"new\n"),
        ))
        .unwrap();
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let gate = Arc::clone(&gate);
            let barrier = Arc::clone(&barrier);
            let decision = if i % 2 == 0 {
                SkillApprovalDecision::ApproveOnce
            } else {
                SkillApprovalDecision::Reject
            };
            let reply = reply(&proposal, decision);
            std::thread::spawn(move || {
                barrier.wait();
                gate.reply(&reply, NOW).unwrap()
            })
        })
        .collect();
    let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners: Vec<_> = outcomes
        .iter()
        .filter(|o| !matches!(o, SkillApprovalCommitOutcome::AlreadyResolved { .. }))
        .collect();
    assert_eq!(winners.len(), 1, "{outcomes:?}");
    let won = tombstone(winners[0]);
    assert!(outcomes.iter().all(|o| tombstone(o) == won));
    let expected: &[u8] = match won.status {
        SkillApprovalResolutionStatus::ApprovedAndApplied => b"new\n",
        SkillApprovalResolutionStatus::Rejected => b"old\n",
        other => panic!("unexpected status {other:?}"),
    };
    assert_eq!(
        fs::read(root.join("skills/demo/SKILL.md")).unwrap(),
        expected
    );
}

#[cfg(unix)]
#[test]
fn modify_keeps_the_executable_bit() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "skills/demo/scripts/run.sh", b"echo old\n");
    let script = root.join("skills/demo/scripts/run.sh");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let gate = gate(root);
    let proposal = gate
        .propose(request(
            Op::Modify,
            "skills/demo/scripts/run.sh",
            None,
            Some(b"echo new\n"),
        ))
        .unwrap();
    gate.reply(&reply(&proposal, SkillApprovalDecision::ApproveOnce), NOW)
        .unwrap();
    assert_eq!(fs::read(&script).unwrap(), b"echo new\n");
    assert_eq!(
        fs::metadata(&script).unwrap().permissions().mode() & 0o777,
        0o755
    );
}

#[test]
fn oversized_files_unsafe_paths_and_malformed_requests_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "skills/big/SKILL.md",
        &vec![b'a'; MAX_SKILL_APPROVAL_FILE_BYTES + 1],
    );
    write(root, "skills/demo/SKILL.md", b"x\n");
    let gate = gate(root);
    assert_eq!(
        gate.propose(request(Op::Modify, "skills/big/SKILL.md", None, Some(b"y")))
            .unwrap_err(),
        SkillApprovalError::TooLarge
    );
    let huge = vec![b'a'; MAX_SKILL_APPROVAL_FILE_BYTES + 1];
    assert_eq!(
        gate.propose(request(
            Op::Modify,
            "skills/demo/SKILL.md",
            None,
            Some(&huge)
        ))
        .unwrap_err(),
        SkillApprovalError::TooLarge
    );
    for path in [
        "",
        "/abs/SKILL.md",
        "../SKILL.md",
        "skills//SKILL.md",
        "skills/./SKILL.md",
        "C:/SKILL.md",
        "skills/SKILL.md:ads",
        "skills/SKILL~1.MD",
    ] {
        assert!(
            matches!(
                gate.propose(request(Op::Create, path, None, Some(b"x"))),
                Err(SkillApprovalError::UnsafePath(_))
            ),
            "{path:?}"
        );
    }
    assert!(matches!(
        gate.propose(request(Op::Modify, "skills/demo/SKILL.md", None, None)),
        Err(SkillApprovalError::InvalidRequest(_))
    ));
    assert!(matches!(
        gate.propose(request(
            Op::Delete,
            "skills/demo/SKILL.md",
            Some("skills/x"),
            None
        )),
        Err(SkillApprovalError::InvalidRequest(_))
    ));
    let mut user_scope = request(Op::Delete, "skills/demo/SKILL.md", None, None);
    user_scope.scope = SkillApprovalScope::User;
    assert_eq!(
        gate.propose(user_scope).unwrap_err(),
        SkillApprovalError::ScopeUnavailable("user")
    );
    assert_eq!(gate.pending_count(), 0);
}

#[test]
fn diff_hunks_split_distant_changes_and_flag_binary() {
    let old: String = (1..=20).map(|i| format!("l{i}\n")).collect();
    let new = old.replace("l2\n", "L2\n").replace("l18\n", "L18\n");
    let (binary, hunks) = diff::unified_hunks(old.as_bytes(), new.as_bytes());
    assert!(!binary);
    let ranges: Vec<_> = hunks
        .iter()
        .map(|h| (h.old_start, h.old_count, h.new_start, h.new_count))
        .collect();
    assert_eq!(ranges, [(1, 5, 1, 5), (15, 6, 15, 6)]);
    assert_eq!(hunks[1].lines[3].kind, SkillDiffLineKind::Deletion);
    assert_eq!(hunks[1].lines[3].text, "l18");
    assert_eq!(hunks[1].lines[4].text, "L18");

    assert_eq!(diff::unified_hunks(b"a\0b", b"x"), (true, Vec::new()));
    assert_eq!(diff::unified_hunks(b"x", &[0xff, 0xfe]), (true, Vec::new()));

    let (_, created) = diff::unified_hunks(b"", b"a\nb\n");
    assert_eq!(
        (
            created[0].old_start,
            created[0].old_count,
            created[0].new_start,
            created[0].new_count
        ),
        (0, 0, 1, 2)
    );

    // Past the edit-distance bound the changed middle is one replace block.
    let old: String = (0..600).map(|i| format!("old {i}\n")).collect();
    let new: String = (0..600).map(|i| format!("new {i}\n")).collect();
    let (_, hunks) = diff::unified_hunks(old.as_bytes(), new.as_bytes());
    assert_eq!(hunks.len(), 1);
    assert_eq!((hunks[0].old_count, hunks[0].new_count), (600, 600));
}

#[cfg(unix)]
#[test]
fn symlinked_and_dangling_ancestors_and_nested_resource_dirs_cannot_bypass_auto_allow() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // 1. Live symlink ancestor with nested non-existent subpath: out -> skills/demo/scripts.
    fs::create_dir_all(root.join("skills/demo/scripts")).unwrap();
    symlink(root.join("skills/demo/scripts"), root.join("out")).unwrap();
    assert!(!auto_allow_permitted(
        &root.join("out/sub/evil.sh"),
        Op::Create,
        true
    ));

    // 2. Dangling symlink ancestor: dangling -> skills/future/scripts (target does not exist yet).
    symlink(root.join("skills/future/scripts"), root.join("dangling")).unwrap();
    assert!(!auto_allow_permitted(
        &root.join("dangling/evil.sh"),
        Op::Create,
        true
    ));
    assert!(!auto_allow_permitted(
        &root.join("dangling/nested/evil.sh"),
        Op::Create,
        true
    ));

    // 3. Relative path resolved against a cwd inside skills/demo/scripts.
    let rel_aliases = fs_ops::aliases_from_base(
        Path::new("sub/evil.sh"),
        Some(&root.join("skills/demo/scripts")),
    )
    .expect("resolve relative aliases");
    assert!(
        rel_aliases.iter().any(|alias| {
            classify_skill_path(&alias.to_string_lossy(), Op::Create).is_protected()
        })
    );

    // 4. Nested folder under skills/ holding scripts/run.sh (no SKILL.md inside extra).
    write(root, "skills/demo/extra/scripts/run.sh", b"echo hi\n");
    assert_eq!(
        classify_skill_path_on_disk(&root.join("skills/demo/extra"), Op::Delete),
        SkillPathClass::SkillFolder
    );
    assert!(!auto_allow_permitted(
        &root.join("skills/demo/extra"),
        Op::Delete,
        true
    ));
    assert!(!auto_allow_permitted(
        &root.join("skills/demo/extra"),
        Op::Rename,
        true
    ));

    // 5. Symlink pointing to a folder containing skills (Delete / Rename).
    write(root, "pkg/skills/alpha/SKILL.md", b"# alpha\n");
    symlink(root.join("pkg"), root.join("pkg_link")).unwrap();
    assert_eq!(
        classify_skill_path_on_disk(&root.join("pkg_link"), Op::Delete),
        SkillPathClass::SkillFolder
    );
    assert!(!auto_allow_permitted(
        &root.join("pkg_link"),
        Op::Rename,
        true
    ));

    // 6. Symlink loop fails closed as Unclassifiable.
    symlink(root.join("loop_b"), root.join("loop_a")).unwrap();
    symlink(root.join("loop_a"), root.join("loop_b")).unwrap();
    assert_eq!(
        classify_skill_path_on_disk(&root.join("loop_a/file.txt"), Op::Create),
        SkillPathClass::Unclassifiable
    );
    assert!(!auto_allow_permitted(
        &root.join("loop_a/file.txt"),
        Op::Create,
        true
    ));
}
