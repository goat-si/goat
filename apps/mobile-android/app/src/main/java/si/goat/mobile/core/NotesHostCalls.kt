package si.goat.mobile.core

import java.security.MessageDigest

/**
 * Host calls behind lane A8's Notes screens. Every call defaults to [hostCallNotAttached]; the live client
 * (M3-INT) overrides them.
 *
 * RN call-site mapping:
 * - [loadNotesEnvironmentAccess]: `notes-state.ts:32-46` (`useNotesPermissions`, `useNoteDraftAccess`) and
 *   `NoteStartWorkRouteScreen.tsx:42,95` (`useEnvironmentServerConfig`, `buildModelOptions`)
 * - [loadNotesFeed]: `rpc/notes.ts:18,41` (`notes:list` / `notes:feed`), `notes-state.ts:48` (`useNotesFeed`)
 * - [readNote]: `rpc/notes.ts:13` (`notes:read`), `NoteRouteScreen.tsx:82`
 * - [writeNote]: `rpc/notes.ts:22` (`notes:write`), `notes-state.ts:62`, `rpc/delivery.ts:22`
 * - [deleteNote]: `rpc/notes.ts:26` (`notes:delete`), `NoteRouteScreen.tsx:83`
 * - [loadNoteWorkTargets]: `rpc/notes.ts:34` (`notes:work-targets`), `NoteStartWorkRouteScreen.tsx:59`
 * - [loadNoteWorkTargetProjects]: `rpc/notes.ts:38` (`notes:work-target-projects`), `NoteStartWorkRouteScreen.tsx:61`
 * - [startNoteWork]: `rpc/notes.ts:30` (`notes:start-work`), `NoteStartWorkRouteScreen.tsx:44`
 * - [mintNoteFileUrl]: `useNoteFiles.ts:47-76` (`assetEnvironment.createUrl` for `note-file`)
 * - [loadNoteOutbox] / [saveNoteOutboxRow] / [removeNoteOutboxRow]: `outbox-store.ts:10-37` (`MobileDatabase`)
 */
interface NotesHostCalls {
    suspend fun loadNotesEnvironmentAccess(environmentId: String): CoreValueResult<NotesEnvironmentAccess> =
        hostCallNotAttached()

    suspend fun loadNotesFeed(environmentId: String): CoreValueResult<NotesFeedSnapshot> =
        hostCallNotAttached()

    suspend fun readNote(environmentId: String, path: String): CoreValueResult<NoteDocumentItem> =
        hostCallNotAttached()

    suspend fun writeNote(
        environmentId: String,
        input: NoteWriteRequest,
    ): CoreValueResult<NoteWriteOutcome> = hostCallNotAttached()

    suspend fun deleteNote(
        environmentId: String,
        path: String,
        baseRevision: String,
    ): CoreValueResult<NoteDeleteOutcome> = hostCallNotAttached()

    suspend fun loadNoteWorkTargets(environmentId: String): CoreValueResult<NoteWorkTargetsSnapshot> =
        hostCallNotAttached()

    suspend fun loadNoteWorkTargetProjects(
        environmentId: String,
        host: String,
    ): CoreValueResult<List<NoteRemoteProject>> = hostCallNotAttached()

    suspend fun startNoteWork(
        environmentId: String,
        input: NoteStartWorkRequest,
    ): CoreValueResult<NoteStartWorkOutcome> = hostCallNotAttached()

    suspend fun mintNoteFileUrl(
        environmentId: String,
        path: String,
        disposition: String? = null,
    ): CoreValueResult<NoteFileMintResult> = hostCallNotAttached()

    suspend fun loadNoteOutbox(): CoreValueResult<List<NoteOutboxRow>> = hostCallNotAttached()

    suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> = hostCallNotAttached()

    suspend fun removeNoteOutboxRow(environmentId: String, path: String): CoreValueResult<Unit> =
        hostCallNotAttached()
}

/** Deterministic in-memory demo implementation for preview and headless render verification only. */
class PreviewNotesHostCalls : NotesHostCalls {
    private val lock = Any()
    private val notesByEnv: MutableMap<String, MutableMap<String, NoteDocumentItem>> = mutableMapOf()
    private val outboxRows: MutableMap<Pair<String, String>, NoteOutboxRow> = linkedMapOf()
    private val startedRequests: MutableMap<String, NoteStartWorkOutcome.Started> = mutableMapOf()
    private var nextThreadIndex = 1
    private var simulatedWriteError: String? = null
    private var offlineEnvironments: MutableSet<String> = mutableSetOf()

    init {
        seedDemoNotes()
    }

    fun setEnvironmentOfflineForPreview(environmentId: String, offline: Boolean) {
        synchronized(lock) {
            if (offline) offlineEnvironments.add(environmentId) else offlineEnvironments.remove(environmentId)
        }
    }

    fun setSimulatedWriteErrorForPreview(message: String?) {
        synchronized(lock) {
            simulatedWriteError = message
        }
    }

    override suspend fun loadNotesEnvironmentAccess(
        environmentId: String,
    ): CoreValueResult<NotesEnvironmentAccess> = synchronized(lock) {
        val known = environmentId in DEMO_ENVIRONMENTS
        val connected = known && environmentId !in offlineEnvironments
        val canWrite = environmentId != ENV_CLOUD_PEN
        CoreValueResult.Success(
            NotesEnvironmentAccess(
                canWrite = canWrite,
                connected = connected,
                knownEnvironment = known,
                models = DEMO_MODELS,
            ),
        )
    }

    override suspend fun loadNotesFeed(environmentId: String): CoreValueResult<NotesFeedSnapshot> =
        synchronized(lock) {
            if (environmentId in offlineEnvironments) {
                return CoreValueResult.Failure("Hub is offline.")
            }
            val envNotes = notesByEnv[environmentId].orEmpty().values.map { it.toSummary() }
            val folders = envNotes.mapNotNull { it.folder }.distinct().sorted()
            CoreValueResult.Success(
                NotesFeedSnapshot(
                    notes = envNotes,
                    folders = folders,
                    truncated = false,
                ),
            )
        }

    override suspend fun readNote(
        environmentId: String,
        path: String,
    ): CoreValueResult<NoteDocumentItem> = synchronized(lock) {
        if (environmentId in offlineEnvironments) {
            return CoreValueResult.Failure("Hub is offline.")
        }
        val doc = notesByEnv[environmentId]?.get(path)
            ?: return CoreValueResult.Failure("Note not found on hub.")
        CoreValueResult.Success(doc)
    }

    override suspend fun writeNote(
        environmentId: String,
        input: NoteWriteRequest,
    ): CoreValueResult<NoteWriteOutcome> = synchronized(lock) {
        simulatedWriteError?.let { return CoreValueResult.Failure(it) }
        if (environmentId in offlineEnvironments) {
            return CoreValueResult.Failure("Hub is offline.")
        }
        val envMap = notesByEnv.getOrPut(environmentId) { linkedMapOf() }
        val existing = envMap[input.path]
        if (input.baseRevision == null && existing != null) {
            return CoreValueResult.Success(NoteWriteOutcome.Exists)
        }
        if (existing != null && input.baseRevision != existing.revision) {
            return CoreValueResult.Success(NoteWriteOutcome.Conflict(existing))
        }
        val title = extractTitle(input.path, input.body)
        val folder = input.path.substringBefore("/", "").takeIf { input.path.contains("/") && it.isNotEmpty() }
        val updated = NoteDocumentItem(
            path = input.path,
            folder = folder,
            title = title,
            status = input.status ?: existing?.status ?: NoteStatus.IDEA,
            pinned = existing?.pinned ?: false,
            preview = extractPreview(input.body),
            threads = existing?.threads ?: emptyList(),
            updatedBy = NoteAuthor.USER,
            revision = sha256Hex("${input.path}:${input.status?.wireName}:${input.body}"),
            updatedAt = "2026-12-19T01:20:00Z",
            size = input.body.toByteArray(Charsets.UTF_8).size,
            body = input.body,
        )
        envMap[input.path] = updated
        CoreValueResult.Success(NoteWriteOutcome.Saved(updated))
    }

    override suspend fun deleteNote(
        environmentId: String,
        path: String,
        baseRevision: String,
    ): CoreValueResult<NoteDeleteOutcome> = synchronized(lock) {
        if (environmentId in offlineEnvironments) {
            return CoreValueResult.Failure("Hub is offline.")
        }
        val envMap = notesByEnv[environmentId] ?: return CoreValueResult.Failure("Note not found on hub.")
        val existing = envMap[path] ?: return CoreValueResult.Failure("Note not found on hub.")
        if (existing.revision != baseRevision) {
            return CoreValueResult.Success(NoteDeleteOutcome.Conflict(existing))
        }
        envMap.remove(path)
        CoreValueResult.Success(NoteDeleteOutcome.Deleted(path))
    }

    override suspend fun loadNoteWorkTargets(
        environmentId: String,
    ): CoreValueResult<NoteWorkTargetsSnapshot> = synchronized(lock) {
        if (environmentId in offlineEnvironments) {
            return CoreValueResult.Failure("Hub is offline.")
        }
        CoreValueResult.Success(
            NoteWorkTargetsSnapshot(
                hubProjects = listOf(
                    NoteHubProject("proj-goat", "goat", "/Users/jun/Developer/goat"),
                    NoteHubProject("proj-docs", "goat-docs", "/Users/jun/Developer/goat-docs"),
                ),
                hosts = listOf(
                    NoteRemoteHost("cc-03", "cc-03 (Linux Builder)", NoteRemoteHostKind.LINKED),
                    NoteRemoteHost("mac-studio", "Mac Studio (SSH)", NoteRemoteHostKind.SSH),
                ),
            ),
        )
    }

    override suspend fun loadNoteWorkTargetProjects(
        environmentId: String,
        host: String,
    ): CoreValueResult<List<NoteRemoteProject>> = synchronized(lock) {
        if (environmentId in offlineEnvironments) {
            return CoreValueResult.Failure("Hub is offline.")
        }
        val projects = when (host) {
            "cc-03" -> listOf(
                NoteRemoteProject("goat", "/home/ubuntu/goat"),
                NoteRemoteProject("goat-pen", "/home/ubuntu/goat-pen"),
            )
            "mac-studio" -> listOf(
                NoteRemoteProject("goat-ios", "/Users/jun/Developer/goat"),
            )
            else -> emptyList()
        }
        CoreValueResult.Success(projects)
    }

    override suspend fun startNoteWork(
        environmentId: String,
        input: NoteStartWorkRequest,
    ): CoreValueResult<NoteStartWorkOutcome> = synchronized(lock) {
        if (environmentId in offlineEnvironments) {
            return CoreValueResult.Failure("Hub is offline.")
        }
        startedRequests[input.requestId]?.let { return CoreValueResult.Success(it) }
        val envMap = notesByEnv[environmentId] ?: return CoreValueResult.Failure("Note not found on hub.")
        val existing = envMap[input.path] ?: return CoreValueResult.Failure("Note not found on hub.")
        val threadId = "thread-note-${nextThreadIndex++}"
        val hostName = (input.target as? NoteWorkTarget.Host)?.host
        val newLink = NoteThreadLink(
            threadId = threadId,
            host = hostName,
            lastResult = NoteThreadResult(runStatus = "running", outcome = null, summary = null),
        )
        val updated = existing.copy(
            status = NoteStatus.DOING,
            threads = existing.threads + newLink,
            revision = sha256Hex("${existing.path}:work:$threadId"),
        )
        envMap[input.path] = updated
        val started = NoteStartWorkOutcome.Started(note = updated, threadId = threadId, host = hostName)
        startedRequests[input.requestId] = started
        CoreValueResult.Success(started)
    }

    override suspend fun mintNoteFileUrl(
        environmentId: String,
        path: String,
        disposition: String?,
    ): CoreValueResult<NoteFileMintResult> = CoreValueResult.Success(
        NoteFileMintResult(
            url = "https://preview.goat.local/notes/$environmentId/$path",
            expiresAtEpochMs = System.currentTimeMillis() + 15 * 60_000L,
        ),
    )

    override suspend fun loadNoteOutbox(): CoreValueResult<List<NoteOutboxRow>> = synchronized(lock) {
        CoreValueResult.Success(outboxRows.values.toList())
    }

    override suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> = synchronized(lock) {
        outboxRows[row.environmentId to row.path] = row
        CoreValueResult.Success(Unit)
    }

    override suspend fun removeNoteOutboxRow(
        environmentId: String,
        path: String,
    ): CoreValueResult<Unit> = synchronized(lock) {
        outboxRows.remove(environmentId to path)
        CoreValueResult.Success(Unit)
    }

    private fun seedDemoNotes() {
        val releaseBody = """
            # Android release checklist

            Verify native navigation parity before tagging the preview build.

            - [x] Verify Notes hub picker and create path validation
            - [ ] Check Compare versions diff in Light and Dark
            - [ ] Confirm Start work sheet detents on Android 15
        """.trimIndent()
        val releaseDoc = buildSeedDoc(
            path = "android/release-checklist.md",
            folder = "android",
            title = "Android release checklist",
            status = NoteStatus.DOING,
            pinned = true,
            preview = "Verify native navigation parity before tagging the preview build.",
            updatedAt = "2026-12-19T01:10:00Z",
            body = releaseBody,
            threads = listOf(
                NoteThreadLink(
                    threadId = "thread-m3b",
                    host = null,
                    lastResult = NoteThreadResult(
                        runStatus = "running",
                        outcome = null,
                        summary = "Waiting for approval to run release verification on preview flavor.",
                    ),
                ),
                NoteThreadLink(
                    threadId = "thread-pen-relay",
                    host = "cc-03 (Linux Builder)",
                    lastResult = NoteThreadResult(
                        runStatus = "completed",
                        outcome = "succeeded",
                        summary = "Backoff capped at 15s with full jitter across mobile reconnects.",
                    ),
                ),
            ),
        )
        val offlineBodyHub = """
            # Field sync notes

            Keep local edits queued while commuting on the train.
        """.trimIndent()
        val offlineDoc = buildSeedDoc(
            path = "android/offline-draft.md",
            folder = "android",
            title = "Field sync notes",
            status = NoteStatus.IDEA,
            pinned = false,
            preview = "Keep local edits queued while commuting on the train.",
            updatedAt = "2026-12-18T22:30:00Z",
            body = offlineBodyHub,
        )
        val conflictHubBody = """
            # Pairing protocol notes

            Use single-use relay tokens with 15-minute expiry.
            Validate QR payload version before opening the channel.
            Log reconnect backoff jitter in diagnostics.
        """.trimIndent()
        val conflictDoc = buildSeedDoc(
            path = "roadmap.md",
            folder = null,
            title = "Pairing protocol notes",
            status = NoteStatus.DOING,
            pinned = false,
            preview = "Use single-use relay tokens with 15-minute expiry.",
            updatedAt = "2026-12-18T20:15:00Z",
            body = conflictHubBody,
        )

        notesByEnv[ENV_MAC_LAN] = linkedMapOf(
            releaseDoc.path to releaseDoc,
            offlineDoc.path to offlineDoc,
            conflictDoc.path to conflictDoc,
        )
        // cc-03 starts empty so switching hubs renders the RN "No notes yet." empty state.
        notesByEnv[ENV_CC03_TS] = linkedMapOf()
        notesByEnv[ENV_CLOUD_PEN] = linkedMapOf(
            "welcome.md" to buildSeedDoc(
                path = "welcome.md",
                folder = null,
                title = "Read-only hub handbook",
                status = NoteStatus.DONE,
                pinned = false,
                preview = "Shared team documentation mirrored from the hub.",
                updatedAt = "2026-12-17T12:00:00Z",
                body = "# Read-only hub handbook\n\nShared team documentation mirrored from the hub.",
            ),
        )

        // Pre-seed one pending offline draft and one unresolved conflict on host-mac-lan.
        outboxRows[ENV_MAC_LAN to offlineDoc.path] = NoteOutboxRow(
            environmentId = ENV_MAC_LAN,
            path = offlineDoc.path,
            body = "$offlineBodyHub\n\n- [ ] Flush queued draft on reconnect",
            status = NoteStatus.DOING,
            baseRevision = offlineDoc.revision,
            localUpdatedAt = 1_766_100_000_000L,
            state = NoteOutboxState.PENDING,
        )
        outboxRows[ENV_MAC_LAN to conflictDoc.path] = NoteOutboxRow(
            environmentId = ENV_MAC_LAN,
            path = conflictDoc.path,
            body = """
                # Pairing protocol notes

                Use single-use relay tokens with 10-minute expiry.
                Validate QR payload version before opening the channel.
                Persist pending drafts in local outbox before flushing.
            """.trimIndent(),
            status = NoteStatus.DONE,
            baseRevision = sha256Hex("older-revision"),
            localUpdatedAt = 1_766_100_100_000L,
            state = NoteOutboxState.CONFLICT,
            current = conflictDoc,
        )
    }

    private fun buildSeedDoc(
        path: String,
        folder: String?,
        title: String,
        status: NoteStatus,
        pinned: Boolean,
        preview: String,
        updatedAt: String,
        body: String,
        threads: List<NoteThreadLink> = emptyList(),
    ): NoteDocumentItem = NoteDocumentItem(
        path = path,
        folder = folder,
        title = title,
        status = status,
        pinned = pinned,
        preview = preview,
        threads = threads,
        updatedBy = NoteAuthor.USER,
        revision = sha256Hex("$path:$status:$body"),
        updatedAt = updatedAt,
        size = body.toByteArray(Charsets.UTF_8).size,
        body = body,
    )

    private fun extractTitle(path: String, body: String): String {
        val heading = Regex("^#\\s+(.+)$", RegexOption.MULTILINE).find(body)?.groupValues?.get(1)?.trim()
        if (!heading.isNullOrEmpty()) return heading.take(200)
        val firstLine = body.lineSequence().map { it.trim() }.firstOrNull { it.isNotEmpty() }
        if (!firstLine.isNullOrEmpty()) return firstLine.take(200)
        return path.substringAfterLast("/").removeSuffix(".md")
    }

    private fun extractPreview(body: String): String = body
        .lineSequence()
        .map { it.trim() }
        .filter { it.isNotEmpty() && !it.startsWith("#") }
        .firstOrNull()
        ?.take(140)
        .orEmpty()

    private fun sha256Hex(value: String): String =
        MessageDigest.getInstance("SHA-256")
            .digest(value.toByteArray(Charsets.UTF_8))
            .joinToString("") { "%02x".format(it) }

    companion object {
        const val ENV_MAC_LAN = "host-mac-lan"
        const val ENV_CC03_TS = "host-cc03-ts"
        const val ENV_CLOUD_PEN = "host-cloud-pen"
        private val DEMO_ENVIRONMENTS = setOf(ENV_MAC_LAN, ENV_CC03_TS, ENV_CLOUD_PEN)

        private val DEMO_MODELS = listOf(
            NoteModelOption(
                key = "anthropic:claude-sonnet-4",
                providerKey = "anthropic",
                providerLabel = "Anthropic",
                label = "Claude Sonnet 4",
                selection = NoteModelSelection("anthropic", "claude-sonnet-4"),
            ),
            NoteModelOption(
                key = "openai:gpt-6.3-astra",
                providerKey = "openai",
                providerLabel = "OpenAI",
                label = "GPT-6.3 Astra",
                selection = NoteModelSelection("openai", "gpt-6.3-astra"),
            ),
            NoteModelOption(
                key = "google:gemini-4-neon",
                providerKey = "google",
                providerLabel = "Google",
                label = "Gemini 4 Neon",
                selection = NoteModelSelection("google", "gemini-4-neon"),
            ),
        )
    }
}
