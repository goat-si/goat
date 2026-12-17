//! Shared setup for the store tests: a scratch threads root, a fixed clock and small helpers.
#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset

use std::path::Path;
use std::sync::Arc;

use goat2_board::store::{BoardStore, FileBoardStore, PostOutcome};
use goat2_board::validate::NoAttachments;
use goat2_board::{AuthenticatedPrincipal, BoardEffectiveWakePolicy, BoardResult, FixedClock};
use goat2_contracts::{
    BoardEventKind, BoardId, BoardMemberId, BoardMembership, BoardPostInput, BoardReadInput,
    BoardTrustPartition, ThreadId,
};

pub const T0: u64 = 1_765_000_000_000;

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub clock: Arc<FixedClock>,
    pub store: FileBoardStore,
    pub owner: ThreadId,
    pub board: BoardId,
}

pub fn open_store(root: &Path, clock: &Arc<FixedClock>) -> FileBoardStore {
    FileBoardStore::open(root.to_path_buf(), clock.clone()).unwrap()
}

pub fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FixedClock::new(T0));
    let store = open_store(dir.path(), &clock);
    let owner = ThreadId::new("thr_owner");
    store
        .create_board(
            &owner,
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .unwrap();
    let board = BoardId::for_owner(&owner);
    Fixture {
        dir,
        clock,
        store,
        owner,
        board,
    }
}

impl Fixture {
    pub fn reopen(&mut self) {
        let store = open_store(self.dir.path(), &self.clock);
        let old = std::mem::replace(&mut self.store, store);
        drop(old);
        self.store = open_store(self.dir.path(), &self.clock);
    }

    pub fn child(&self, name: &str) -> (AuthenticatedPrincipal, BoardMembership) {
        let thread = ThreadId::new(name);
        let member = self
            .store
            .add_child(&self.board, &thread, BoardTrustPartition::Personal)
            .unwrap();
        (AuthenticatedPrincipal::personal_thread(thread), member)
    }

    pub fn owner_caller(&self) -> AuthenticatedPrincipal {
        AuthenticatedPrincipal::personal_thread(self.owner.clone())
    }

    pub fn post(
        &self,
        caller: &AuthenticatedPrincipal,
        text: &str,
        request: &str,
    ) -> BoardResult<PostOutcome> {
        self.post_input(caller, self.input(BoardEventKind::Progress, text, request))
    }

    pub fn input(&self, kind: BoardEventKind, text: &str, request: &str) -> BoardPostInput {
        BoardPostInput {
            channel: None,
            outcome_id: None,
            board_id: self.board.clone(),
            kind,
            text: text.into(),
            to: Vec::new(),
            broadcast: false,
            reply_to: None,
            urgent: false,
            attachment_ids: Vec::new(),
            client_request_id: request.into(),
        }
    }

    pub fn post_input(
        &self,
        caller: &AuthenticatedPrincipal,
        input: BoardPostInput,
    ) -> BoardResult<PostOutcome> {
        self.store.post(caller, &input, &NoAttachments)
    }

    pub fn read_all(&self, caller: &AuthenticatedPrincipal) -> goat2_contracts::BoardReadResult {
        self.store
            .read(
                caller,
                &BoardReadInput {
                    tail: None,
                    seqs: vec![],
                    channel: None,
                    compact: false,
                    board_id: self.board.clone(),
                    after_seq: None,
                    epoch: None,
                    limit: None,
                    query: None,
                },
            )
            .unwrap()
    }

    pub fn read_after(
        &self,
        caller: &AuthenticatedPrincipal,
        after: u64,
    ) -> BoardResult<goat2_contracts::BoardReadResult> {
        let epoch = self.store.summary(&self.board).unwrap().unwrap().epoch;
        self.store.read(
            caller,
            &BoardReadInput {
                tail: None,
                seqs: vec![],
                channel: None,
                compact: false,
                board_id: self.board.clone(),
                after_seq: Some(after),
                epoch: Some(epoch),
                limit: None,
                query: None,
            },
        )
    }
}

pub fn member_ids(members: &[&BoardMembership]) -> Vec<BoardMemberId> {
    members.iter().map(|m| m.member_id.clone()).collect()
}
