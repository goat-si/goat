package si.goat.mobile.core

/**
 * Host calls behind lane A8's Media screens. Every call defaults to [hostCallNotAttached]; the live client
 * (M3-INT) overrides them.
 */
interface MediaHostCalls

/** Demo data for the preview and demo launch only. */
class PreviewMediaHostCalls : MediaHostCalls
