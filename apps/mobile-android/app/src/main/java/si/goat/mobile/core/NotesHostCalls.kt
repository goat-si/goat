package si.goat.mobile.core

/**
 * Host calls behind lane A8's Notes screens. Every call defaults to [hostCallNotAttached]; the live client
 * (M3-INT) overrides them.
 */
interface NotesHostCalls

/** Demo data for the preview and demo launch only. */
class PreviewNotesHostCalls : NotesHostCalls
