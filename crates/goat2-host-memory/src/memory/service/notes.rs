//! `MemoryService` turn receipts and unified bot notes.

use super::*;

impl MemoryService {
    /// Shared bounded store of structured per-turn memory receipts.
    pub fn receipts(&self) -> &Arc<TurnMemoryReceiptStore> {
        &self.receipts
    }

    /// Shared unified bot-notes store and BM25/FTS5 CJK index.
    pub fn bot_notes(&self) -> &Arc<UnifiedBotNotesStore> {
        &self.bot_notes
    }

    /// Shared fact-checked dreaming consolidation engine.
    pub fn dream_engine(&self) -> &Arc<MemoryDreamEngine> {
        &self.dream
    }

    /// Binds `turn_id` as the active receipt turn for `thread_id`.
    pub fn begin_turn_receipt(&self, thread_id: &ThreadId, turn_id: impl Into<String>) {
        self.receipts.begin_turn(thread_id, turn_id);
    }

    /// Clears the active receipt turn binding for `thread_id`.
    pub fn end_turn_receipt(&self, thread_id: &ThreadId) {
        self.receipts.end_turn(thread_id);
    }

    /// Returns the recorded receipt for a specific `(thread_id, turn_id)` pair.
    pub fn turn_receipt(&self, thread_id: &ThreadId, turn_id: &str) -> Option<TurnMemoryReceipt> {
        self.receipts.receipt_for_turn(thread_id, turn_id)
    }

    /// Returns the most recently recorded turn receipt for `thread_id`.
    pub fn latest_turn_receipt(&self, thread_id: &ThreadId) -> Option<TurnMemoryReceipt> {
        self.receipts.latest_receipt(thread_id)
    }

    /// Returns all retained turn receipts for `thread_id` in chronological order.
    pub fn thread_turn_receipts(&self, thread_id: &ThreadId) -> Vec<TurnMemoryReceipt> {
        self.receipts.receipts_for_thread(thread_id)
    }

    /// Lists a bot's authoritative standing notes and refreshes its isolated index partition.
    pub async fn list_bot_notes_unified(
        &self,
        bot_id: String,
    ) -> Result<ChannelListBotNotesResult, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || store.list_bot_notes(&bot_id))
            .await
            .map_err(|e| {
                BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes worker failed: {e}"
                )))
            })?
    }

    /// Atomically replaces a bot's notes with optimistic concurrency and re-indexes that bot's
    /// active notes in the shared BM25/FTS5 CJK index.
    pub async fn write_bot_notes_unified(
        &self,
        bot_id: String,
        text: String,
        expected_revision: Option<String>,
    ) -> Result<ChannelListBotNotesResult, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || {
            store.write_bot_notes(&bot_id, &text, expected_revision.as_deref())
        })
        .await
        .map_err(|e| {
            BotNotesError::Io(std::io::Error::other(format!(
                "bot notes worker failed: {e}"
            )))
        })?
    }

    /// Searches one bot's active standing notes via the unified BM25/FTS5 CJK index with strict
    /// per-bot/per-scope isolation.
    pub async fn search_bot_notes(
        &self,
        bot_id: String,
        query: String,
        limit: usize,
    ) -> Result<BotNoteSearchResult, BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || store.search_bot_notes(&bot_id, &query, limit))
            .await
            .map_err(|e| {
                BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes worker failed: {e}"
                )))
            })?
    }

    /// Removes one bot's derived index entries without touching any other bot.
    pub async fn remove_bot_notes_index(&self, bot_id: String) -> Result<(), BotNotesError> {
        let store = Arc::clone(&self.bot_notes);
        tokio::task::spawn_blocking(move || store.remove_bot_index(&bot_id))
            .await
            .map_err(|e| {
                BotNotesError::Io(std::io::Error::other(format!(
                    "bot notes worker failed: {e}"
                )))
            })?
    }
}
