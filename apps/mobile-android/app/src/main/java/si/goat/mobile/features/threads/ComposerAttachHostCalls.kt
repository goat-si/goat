package si.goat.mobile.features.threads

import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.hostCallNotAttached

/**
 * Server file-attachment capability advertised by `serverConfig.environment.capabilities`.
 *
 * Mirrors RN `apps/mobile/src/features/threads/ThreadComposer.tsx:844`
 * (`props.serverConfig?.environment.capabilities.fileAttachments`) and
 * `apps/mobile/src/state/use-composer-attachment-actions.ts:68,81`
 * (`capabilities?.attachmentUploads`, `capabilities?.fileAttachments?.maxUploadBytes`).
 */
data class ComposerFileAttachmentCapability(
    val supported: Boolean,
    val maxUploadBytes: Long = DEFAULT_FILE_UPLOAD_MAX_BYTES,
    val attachmentUploadsEnabled: Boolean = true,
) {
    companion object {
        const val DEFAULT_FILE_UPLOAD_MAX_BYTES: Long = 50L * 1024L * 1024L
    }
}

/**
 * Per-thread persistence mode state shown in the composer `+` menu.
 *
 * Mirrors RN `apps/mobile/src/features/threads/threadPersistence.ts:8-41` (`PersistenceToggle`)
 * and `apps/mobile/src/features/threads/ComposerAttachmentButton.tsx:45-53`.
 */
data class ThreadPersistenceState(
    val supported: Boolean,
    val enabled: Boolean,
    val disabled: Boolean = false,
)

/**
 * Host calls behind the composer `+` attachment menu (file-attachment server capability and
 * per-thread persistence mode). Every call defaults to [hostCallNotAttached]; the live client
 * (`M3-INT`) overrides them.
 */
interface ComposerAttachHostCalls {
    /**
     * RN call site: `apps/mobile/src/features/threads/ThreadComposer.tsx:844` and
     * `apps/mobile/src/state/use-composer-attachment-actions.ts:68,81`.
     */
    suspend fun getComposerFileAttachmentCapability(
        environmentId: String,
    ): CoreValueResult<ComposerFileAttachmentCapability> = hostCallNotAttached()

    /**
     * RN call site: `apps/mobile/src/features/threads/QuestionAttachments.tsx:135-136`
     * (`configs.get(environmentId)?.environment.capabilities.questionAttachments`).
     */
    suspend fun getQuestionAttachmentsCapability(
        environmentId: String,
    ): CoreValueResult<Boolean> = hostCallNotAttached()

    /**
     * RN call site: `apps/mobile/src/features/threads/threadPersistence.ts:27` (`persistenceToggle`)
     * and `apps/mobile/src/features/threads/ThreadComposer.tsx:841`.
     */
    suspend fun getThreadPersistenceState(
        threadId: String,
    ): CoreValueResult<ThreadPersistenceState> = hostCallNotAttached()

    /**
     * RN call site: `apps/mobile/src/features/threads/threadPersistence.ts:38`
     * (`apply(withPersistence(selection, descriptors, !enabled))`).
     */
    suspend fun setThreadPersistenceEnabled(
        threadId: String,
        enabled: Boolean,
    ): CoreValueResult<ThreadPersistenceState> = hostCallNotAttached()
}

/** Deterministic demo data for preview, demo launch, and headless contact-sheet renders only. */
class PreviewComposerAttachHostCalls(
    private val supportsFiles: Boolean = true,
    private val maxUploadBytes: Long = ComposerFileAttachmentCapability.DEFAULT_FILE_UPLOAD_MAX_BYTES,
    private val supportsPersistence: Boolean = true,
    initialEnabledByThread: Map<String, Boolean> = emptyMap(),
    private val supportsQuestionAttachments: Boolean = true,
) : ComposerAttachHostCalls {
    private val lock = Any()
    private val enabledByThread = initialEnabledByThread.toMutableMap()

    override suspend fun getComposerFileAttachmentCapability(
        environmentId: String,
    ): CoreValueResult<ComposerFileAttachmentCapability> = CoreValueResult.Success(
        ComposerFileAttachmentCapability(
            supported = supportsFiles,
            maxUploadBytes = maxUploadBytes,
            attachmentUploadsEnabled = supportsFiles,
        ),
    )

    override suspend fun getQuestionAttachmentsCapability(
        environmentId: String,
    ): CoreValueResult<Boolean> = CoreValueResult.Success(supportsQuestionAttachments)

    override suspend fun getThreadPersistenceState(
        threadId: String,
    ): CoreValueResult<ThreadPersistenceState> {
        val enabled = synchronized(lock) { enabledByThread[threadId] ?: false }
        return CoreValueResult.Success(
            ThreadPersistenceState(
                supported = supportsPersistence,
                enabled = enabled,
                disabled = false,
            ),
        )
    }

    override suspend fun setThreadPersistenceEnabled(
        threadId: String,
        enabled: Boolean,
    ): CoreValueResult<ThreadPersistenceState> {
        synchronized(lock) {
            enabledByThread[threadId] = enabled
        }
        return CoreValueResult.Success(
            ThreadPersistenceState(
                supported = supportsPersistence,
                enabled = enabled,
                disabled = false,
            ),
        )
    }
}
