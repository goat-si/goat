//! Persistent registry-forget queue. Port of `pen/internal/daemon/forgets.go:25-145`.
//!
//! The mutex orders the in-memory queue before the store's file lock; it is never held over an await.
//! The admission integrator will connect this book to the forget task and account cleanup.
#![allow(dead_code)]

use std::sync::Mutex;

use goat2_pen_store::dirs::Home;
use goat2_pen_store::forgets::{Forgets, PendingForget};
use tokio::sync::Notify;

pub(crate) struct ForgetBook {
    home: Home,
    state: Mutex<Forgets>,
    pub(crate) kick: Notify,
}

impl ForgetBook {
    pub(crate) fn load(home: &Home) -> Result<Self, String> {
        Ok(Self {
            home: home.clone(),
            state: Mutex::new(home.load_forgets().map_err(|e| e.to_string())?),
            kick: Notify::new(),
        })
    }

    pub(crate) fn add(&self, items: &[PendingForget]) -> Result<(), String> {
        let result = {
            let mut state = self.state.lock().unwrap();
            state.list.extend_from_slice(items);
            self.home.save_forgets(&state).map_err(|e| e.to_string())
        };
        self.kick.notify_one();
        result
    }

    pub(crate) fn pending(&self) -> Vec<PendingForget> {
        self.state.lock().unwrap().list.clone()
    }

    pub(crate) fn done(&self, item: &PendingForget) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if let Some(index) = state.list.iter().position(|f| f == item) {
            state.list.remove(index);
        }
        state.refused.retain(|f| f != item);
        self.home.save_forgets(&state).map_err(|e| e.to_string())
    }

    pub(crate) fn mark_refused(&self, item: &PendingForget, refused: bool) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if state.refused.contains(item) == refused {
            return Ok(());
        }
        if refused {
            state.refused.push(item.clone());
        } else {
            state.refused.retain(|f| f != item);
        }
        self.home.save_forgets(&state).map_err(|e| e.to_string())
    }

    pub(crate) fn refused_list(&self) -> Vec<PendingForget> {
        let state = self.state.lock().unwrap();
        state
            .list
            .iter()
            .filter(|f| state.refused.contains(f))
            .cloned()
            .collect()
    }

    pub(crate) fn clear_all(&self) -> Result<usize, String> {
        let mut state = self.state.lock().unwrap();
        let count = state.list.len();
        if count == 0 && state.refused.is_empty() {
            return Ok(0);
        }
        state.list.clear();
        state.refused.clear();
        self.home.save_forgets(&state).map_err(|e| e.to_string())?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_pen_proto::wire::ChannelTag;

    #[test]
    fn duplicates_refusals_and_restart_match_go_book() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(ChannelTag::Release, dir.path(), None).unwrap();
        let book = ForgetBook::load(&home).unwrap();
        let f = PendingForget {
            node_id: "node".into(),
            login_url: "https://login".into(),
        };
        book.add(&[f.clone(), f.clone()]).unwrap();
        book.mark_refused(&f, true).unwrap();
        assert_eq!(book.refused_list(), vec![f.clone(), f.clone()]);
        let loaded = ForgetBook::load(&home).unwrap();
        assert_eq!(loaded.pending(), vec![f.clone(), f.clone()]);
        loaded.done(&f).unwrap();
        assert_eq!(loaded.pending(), vec![f.clone()]);
        assert!(loaded.refused_list().is_empty());
        assert_eq!(loaded.clear_all().unwrap(), 1);
        assert!(ForgetBook::load(&home).unwrap().pending().is_empty());
    }
}
