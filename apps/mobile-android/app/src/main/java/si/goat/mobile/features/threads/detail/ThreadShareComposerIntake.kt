package si.goat.mobile.features.threads.detail

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Looper
import android.provider.OpenableColumns
import android.widget.Toast
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.R
import si.goat.mobile.designsystem.l10n.firstLocale
import si.goat.mobile.features.git.GitInitPatchStrings
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.fileAttachmentTooLargeMessage
import si.goat.mobile.features.threads.attach.resolve
import si.goat.mobile.navigation.GoatThreadRef
import java.io.File
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

data class ValidatedShareAttachment(
    val uri: Uri,
    val name: String,
    val mimeType: String?,
    val sizeBytes: Long,
)

data class ValidatedIncomingShare(
    val text: String,
    val attachments: List<ValidatedShareAttachment>,
    val warnings: List<String>,
)

/**
 * Thread-scoped feedback bridge for `PAR-06` share intents routed directly into an open thread
 * composer so [ThreadDetailScreen] can surface budget/MIME warnings cleanly.
 */
object ThreadShareComposerBridge {
    private val _notices = MutableStateFlow<Map<String, String>>(emptyMap())
    val notices: StateFlow<Map<String, String>> = _notices.asStateFlow()

    fun recordNotice(threadKey: String, message: String) {
        val clean = message.trim()
        if (threadKey.isBlank() || clean.isEmpty()) return
        _notices.update { it + (threadKey to clean) }
    }

    fun consumeNotice(threadKey: String): String? {
        var removed: String? = null
        _notices.update { current ->
            removed = current[threadKey]
            if (removed != null) current - threadKey else current
        }
        return removed
    }

    fun clear() {
        _notices.value = emptyMap()
    }
}

/**
 * Private copies of files the person picked, or another app shared or offered. Android withdraws the read permission on their content://
 * address, so a draft that waits needs its own file. They live in noBackupFilesDir: the cache may be emptied while a
 * draft waits, and other apps' files do not belong in the cloud backup. New Task copies go with their draft; thread
 * copies are removed after [MAX_AGE_MS] unless the thread's draft still uses them.
 */
internal object DurableAttachmentCopies {
    private const val DRAFTS = "shared-attachments/new-task"
    private const val THREADS = "shared-attachments/threads"
    private const val DAY_MS = 24L * 60L * 60L * 1000L
    private const val MAX_AGE_MS = 30L * DAY_MS
    private const val MAX_COPY_BYTES = 50L * 1024L * 1024L
    private const val MAX_LENGTH_WAIT_MS = 300L
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val started = ConcurrentHashMap<String, Deferred<File?>>()

    /** Copies for a thread's draft that are still running, by address, and those a queued message took over. */
    private val threadCopies = ConcurrentHashMap<String, Deferred<File?>>()
    private val takenByOutbox = ConcurrentHashMap.newKeySet<String>()
    @Volatile private var app: Context? = null

    /** Starts copying [uri] for a new task now, while its permission is fresh; [obtain] hands the result over. */
    fun start(context: Context, uri: String, name: String) {
        started[uri] = copyAsync(context, DRAFTS, uri, name)
    }

    /** The private copy of [uri], or null when it cannot be read (the caller keeps the original address). */
    suspend fun obtain(context: Context, uri: String, name: String): File? =
        (started.remove(uri) ?: copyAsync(context, DRAFTS, uri, name)).await()

    /**
     * The length the opened file names, or 0. Always runs off the Main thread with a short timeout
     * so cloud document providers never cause an ANR.
     */
    suspend fun lengthOfSuspend(
        context: Context,
        uri: Uri,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    ): Long = withContext(ioDispatcher) {
        withTimeoutOrNull(MAX_LENGTH_WAIT_MS) {
            runCatching { context.contentResolver.openAssetFileDescriptor(uri, "r")?.use { it.length } }.getOrNull()
        }
    }?.coerceAtLeast(0L) ?: 0L

    /** Non-blocking synchronous fallback; returns 0 on the Main thread to avoid blocking Binder IPC. */
    fun lengthOf(context: Context, uri: Uri): Long {
        if (Looper.myLooper() == Looper.getMainLooper()) return 0L
        return runCatching { context.contentResolver.openAssetFileDescriptor(uri, "r")?.use { it.length } }
            .getOrNull()
            ?.coerceAtLeast(0L)
            ?: 0L
    }

    /**
     * A photo this app turned into a JPEG, as a file of its own. Any kind of draft can hold it, so it goes the way of the outbox
     * copies: gone after [MAX_AGE_MS].
     */
    fun saveConverted(context: Context, jpeg: ByteArray): File? {
        val target = File(File(context.noBackupFilesDir, "$THREADS/converted"), UUID.randomUUID().toString() + ".jpg")
        val saved = runCatching {
            target.parentFile?.mkdirs()
            // The sweep of the thread copies may never start for somebody who only picks photos.
            target.parentFile?.listFiles()?.filter { isOlder(it, MAX_AGE_MS) }?.forEach { it.delete() }
            target.writeBytes(jpeg)
        }.isSuccess
        if (!saved) target.delete()
        return target.takeIf { saved }
    }

    /** Deletes New Task copies no draft uses any more; an address outside their folder is ignored. */
    fun removeDraftCopies(context: Context, uris: Set<String>) {
        if (uris.isEmpty()) return
        val folder = File(context.noBackupFilesDir, DRAFTS)
        scope.launch {
            uris.mapNotNull { Uri.parse(it).path }.map(::File).filter { it.parentFile == folder }.forEach { it.delete() }
        }
    }

    /** At start-up: New Task copies of an earlier run that no saved draft in [keep] uses. */
    fun sweepDraftCopies(context: Context, keep: Set<String>) {
        val folder = File(context.noBackupFilesDir, DRAFTS)
        scope.launch {
            folder.listFiles()?.filter { isOlder(it, DAY_MS) && Uri.fromFile(it).toString() !in keep }?.forEach { it.delete() }
        }
    }

    fun copyInto(context: Context, threadKey: String, files: List<ValidatedShareAttachment>, drafts: ThreadDraftStore) =
        copyAddresses(context, threadKey, files.map { it.uri.toString() to it.name }, drafts)

    /** Files from the composer's own pickers: their addresses stop working when the app is killed, like shared ones. */
    fun keepPicked(context: Context, threadKey: String, picked: List<ComposerAttachment>, drafts: ThreadDraftStore) =
        copyAddresses(context, threadKey, picked.filter { it.hasTemporaryAddress }.map { it.uriString.orEmpty() to it.name }, drafts)

    /** [attachments] of a message about to wait in the outbox, each reading from this app's own copy where one can be made. */
    suspend fun forOutbox(attachments: List<ComposerAttachment>): List<ComposerAttachment> = attachments.map { attachment ->
        val uri = attachment.uriString?.takeIf { it.startsWith("content:", ignoreCase = true) } ?: return@map attachment
        val running = threadCopies[uri]?.also { takenByOutbox += uri }
        val local = running?.await()?.takeIf { it.exists() }
            ?: app?.let { copyAsync(it, "$THREADS/outbox", uri, attachment.name).await() }
        if (local == null) attachment else attachment.withLocalCopy(uri, local)
    }

    private fun copyAddresses(context: Context, threadKey: String, files: List<Pair<String, String>>, drafts: ThreadDraftStore) {
        if (files.isEmpty()) return
        val threads = File(context.noBackupFilesDir, THREADS)
        scope.launch { sweepThreadCopies(threads, drafts) }
        for ((uri, name) in files) {
            val copy = copyAsync(context, THREADS + "/" + Uri.encode(threadKey), uri, name)
            threadCopies[uri] = copy
            scope.launch {
                val local = copy.await()
                threadCopies.remove(uri, copy)
                if (local == null) return@launch
                val draft = drafts.mutate(threadKey) { draft -> draft.copy(attachments = draft.attachments.map { it.withLocalCopy(uri, local) }) }
                if (!draft.uses(local) && !takenByOutbox.remove(uri)) local.delete()
            }
        }
    }

    private fun sweepThreadCopies(threads: File, drafts: ThreadDraftStore) {
        for (folder in threads.listFiles().orEmpty()) {
            val draft = drafts.get(Uri.decode(folder.name))
            folder.listFiles()?.filter { isOlder(it, MAX_AGE_MS) && !draft.uses(it) }?.forEach { it.delete() }
        }
    }

    private fun ThreadDraftEntry.uses(file: File): Boolean = Uri.fromFile(file).toString().let { uri -> attachments.any { it.uriString == uri } }

    private fun isOlder(file: File, ageMs: Long): Boolean = file.lastModified() in 1L until System.currentTimeMillis() - ageMs

    private fun copyAsync(context: Context, folder: String, uri: String, name: String): Deferred<File?> {
        val owner = context.applicationContext.also { app = it }
        return scope.async { copy(owner, File(owner.noBackupFilesDir, folder), uri, name) }
    }

    private fun copy(context: Context, folder: File, uri: String, name: String): File? {
        // The attachment keeps its own name; a long one in Hangul would not fit in a file name.
        val extension = name.substringAfterLast('.', "").filter { it.isLetterOrDigit() && it.code < 128 }.take(10)
        val target = File(folder, UUID.randomUUID().toString() + if (extension.isEmpty()) "" else ".$extension")
        val copied = runCatching {
            folder.mkdirs()
            val input = checkNotNull(context.contentResolver.openInputStream(Uri.parse(uri)))
            input.use { source ->
                target.outputStream().use { sink ->
                    val buffer = ByteArray(64 * 1024)
                    var total = 0L
                    while (true) {
                        val count = source.read(buffer)
                        if (count < 0) break
                        total += count
                        check(total <= MAX_COPY_BYTES)
                        sink.write(buffer, 0, count)
                    }
                    check(total > 0L)
                }
            }
        }.isSuccess
        if (!copied) target.delete()
        return target.takeIf { copied }
    }
}

/** This attachment reading from [local] when it still points at [uri]. */
internal fun ComposerAttachment.withLocalCopy(uri: String, local: File): ComposerAttachment =
    if (uriString != uri) this else copy(uriString = Uri.fromFile(local).toString(), sizeBytes = sizeBytes?.takeIf { it > 0L } ?: local.length())

/**
 * Hardened `PAR-06` validator and router for Android `ACTION_SEND` / `ACTION_SEND_MULTIPLE` share
 * intents. Enforces strict external `content://` URI allowlisting, executable MIME rejection,
 * unsafe scheme/text sanitization, and attachment count/size budgets before routing either into
 * the currently open thread composer or into the sanitized New Task intake inbox.
 */
object ShareIntentIntake {
    const val MAX_ATTACHMENTS: Int = 10
    const val MAX_COMPOSER_ATTACHMENTS: Int = 100
    const val MAX_FILE_BYTES: Long = 25L * 1024L * 1024L
    const val MAX_TOTAL_BYTES: Long = 50L * 1024L * 1024L
    const val MAX_TEXT_CHARS: Int = 32_768
    private const val MAX_SHOWN_NAMES = 3
    private const val MAX_SHOWN_NAME = 40

    private val MIME_TOKEN_REGEX = Regex("^[a-z0-9][a-z0-9!#\$&^_.+-]{0,63}/[a-z0-9][a-z0-9!#\$&^_.+-]{0,63}$")

    private val BLOCKED_MIME_TYPES: Set<String> = setOf(
        "application/vnd.android.package-archive",
        "application/x-dex",
        "application/x-executable",
        "application/x-sh",
        "application/x-shellscript",
        "text/x-shellscript",
        "application/x-msdownload",
        "application/x-dosexec",
        "application/x-msi",
        "application/x-bat",
    )

    private val BLOCKED_EXTENSIONS: Set<String> = setOf(
        "apk", "dex", "exe", "msi", "bat", "cmd", "sh", "com", "scr", "jar",
    )

    private val UNSAFE_TEXT_SCHEMES: List<String> = listOf(
        "javascript:",
        "vbscript:",
        "data:",
    )

    enum class RouteDestination {
        ACTIVE_THREAD_COMPOSER,
        NEW_TASK_SHEET,
        REJECTED,
    }

    fun validateIntent(
        context: Context,
        intent: Intent?,
        mimeResolver: (Uri) -> String? = { uri ->
            runCatching { context.contentResolver.getType(uri) }.getOrNull()
        },
        metadataResolver: (Uri) -> Pair<String, Long> = { uri ->
            queryUriNameAndSize(context, uri)
        },
    ): ValidatedIncomingShare? = inspectIntent(context, intent, mimeResolver, metadataResolver)
        ?.takeUnless { it.text.isEmpty() && it.attachments.isEmpty() }

    /** Off-main-thread suspend validator executing all ContentResolver MIME/metadata/length queries on [ioDispatcher]. */
    suspend fun validateIntentAsync(
        context: Context,
        intent: Intent?,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        mimeResolver: (Uri) -> String? = { uri ->
            runCatching { context.contentResolver.getType(uri) }.getOrNull()
        },
        metadataResolver: suspend (Uri) -> Pair<String, Long> = { uri ->
            queryUriNameAndSizeAsync(context, uri, ioDispatcher)
        },
    ): ValidatedIncomingShare? = inspectIntentAsync(context, intent, ioDispatcher, mimeResolver, metadataResolver)
        ?.takeUnless { it.text.isEmpty() && it.attachments.isEmpty() }

    /** Off-main-thread counterpart to [inspectIntent] for activity share delivery without blocking the UI thread. */
    private suspend fun inspectIntentAsync(
        context: Context,
        intent: Intent?,
        ioDispatcher: CoroutineDispatcher,
        mimeResolver: (Uri) -> String?,
        metadataResolver: suspend (Uri) -> Pair<String, Long>,
    ): ValidatedIncomingShare? = withContext(ioDispatcher) {
        if (intent == null) return@withContext null
        val action = intent.action ?: return@withContext null
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return@withContext null
        val rawUris = extractSharedUris(action, intent).distinct()
        val resolvedMimes = HashMap<Uri, String?>(rawUris.size)
        val resolvedMeta = HashMap<Uri, Pair<String, Long>>(rawUris.size)
        var allowedCount = 0
        for (uri in rawUris) {
            if (!isAllowedExternalContentUri(context, uri)) continue
            if (allowedCount >= MAX_ATTACHMENTS) break
            allowedCount += 1
            resolvedMimes[uri] = mimeResolver(uri)
            resolvedMeta[uri] = metadataResolver(uri)
        }
        inspectIntent(
            context = context,
            intent = intent,
            mimeResolver = { uri -> resolvedMimes[uri] },
            metadataResolver = { uri -> resolvedMeta[uri] ?: ("shared-file" to 0L) },
        )
    }

    /** Like [validateIntent], but a share with nothing left still says why in its warnings. Null when this is no share. */
    private fun inspectIntent(
        context: Context,
        intent: Intent?,
        mimeResolver: (Uri) -> String?,
        metadataResolver: (Uri) -> Pair<String, Long>,
    ): ValidatedIncomingShare? {
        if (intent == null) return null
        val action = intent.action ?: return null
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return null

        val warnings = ArrayList<ComposerAttachText>()

        val subject = sanitizeSharedText(readExtra { intent.getCharSequenceExtra(Intent.EXTRA_SUBJECT)?.toString() })
        val body = sanitizeSharedText(readExtra { intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString() })
        val rawCombined = when {
            subject.isNotEmpty() && body.isNotEmpty() && !body.contains(subject) -> "$subject\n$body"
            body.isNotEmpty() -> body
            else -> subject
        }
        val combinedText = when {
            isUnsafeStandaloneScheme(rawCombined) -> {
                warnings.add(ComposerAttachText.Res(R.string.a8_composer_err_unsupported_file_type, rawCombined.take(MAX_SHOWN_NAME)))
                ""
            }
            rawCombined.length > MAX_TEXT_CHARS -> {
                warnings.add(ComposerAttachText.Raw(textCutMessage(context)))
                rawCombined.substring(0, MAX_TEXT_CHARS)
            }
            else -> rawCombined
        }

        val rawUris = extractSharedUris(action, intent)
        val fallbackIntentMime = normalizeMime(intent.type)?.takeUnless { it == "*/*" || it.endsWith("/*") }
        val accepted = ArrayList<ValidatedShareAttachment>()
        var totalBytes = 0L
        val unreadable = ArrayList<String>()
        val unsupported = ArrayList<String>()
        val tooLarge = ArrayList<String>()
        val overTotal = ArrayList<String>()
        var overCount = false

        for (uri in rawUris.distinct()) {
            if (!isAllowedExternalContentUri(context, uri)) {
                // Not asked for its name: it may be a private file of this app.
                unreadable += sanitizeFilename(uri.lastPathSegment.orEmpty())
                continue
            }
            if (accepted.size >= MAX_ATTACHMENTS) {
                overCount = true
                continue
            }
            val resolvedMime = normalizeMime(mimeResolver(uri)) ?: fallbackIntentMime
            val (rawName, sizeBytes) = metadataResolver(uri)
            val safeName = sanitizeFilename(rawName)
            val blocked = if (resolvedMime == null) isBlockedFilenameExtension(safeName) else !isAllowedMimeType(resolvedMime)
            if (blocked) {
                unsupported += safeName
                continue
            }
            if (sizeBytes > MAX_FILE_BYTES) {
                tooLarge += safeName
                continue
            }
            if (sizeBytes > 0L && totalBytes + sizeBytes > MAX_TOTAL_BYTES) {
                overTotal += safeName
                continue
            }
            totalBytes += sizeBytes.coerceAtLeast(0L)
            accepted.add(
                ValidatedShareAttachment(
                    uri = uri,
                    name = safeName,
                    mimeType = resolvedMime,
                    sizeBytes = sizeBytes.coerceAtLeast(0L),
                ),
            )
        }

        if (tooLarge.isNotEmpty()) warnings.add(fileAttachmentTooLargeMessage(shownNames(tooLarge), MAX_FILE_BYTES))
        if (overTotal.isNotEmpty()) warnings.add(fileAttachmentTooLargeMessage(shownNames(overTotal), MAX_TOTAL_BYTES))
        if (unsupported.isNotEmpty()) warnings.add(ComposerAttachText.Res(R.string.a8_composer_err_unsupported_file_type, shownNames(unsupported)))
        if (unreadable.isNotEmpty()) warnings.add(ComposerAttachText.Res(R.string.a8_composer_err_failed_to_read, shownNames(unreadable)))
        if (overCount) warnings.add(ComposerAttachText.Res(R.string.a8_composer_err_max_files, MAX_ATTACHMENTS))

        return ValidatedIncomingShare(
            text = combinedText,
            attachments = accepted,
            warnings = warnings.map { it.resolve(context.resources) },
        )
    }

    /** The names a message can hold, shortened so it stays readable. */
    private fun shownNames(names: List<String>): String {
        val shown = names.take(MAX_SHOWN_NAMES).joinToString(", ") { if (it.length <= MAX_SHOWN_NAME) it else it.take(MAX_SHOWN_NAME - 1) + "\u2026" }
        return if (names.size <= MAX_SHOWN_NAMES) shown else "$shown, +${names.size - MAX_SHOWN_NAMES}"
    }

    private fun textCutMessage(context: Context): String =
        if (GitInitPatchStrings.isKorean(context.resources.configuration.firstLocale)) "공유한 텍스트가 길어서 앞의 ${MAX_TEXT_CHARS}자만 추가했어요."
        else "The shared text was too long, so only its first $MAX_TEXT_CHARS characters were added."

    fun routeShareIntent(
        context: Context,
        intent: Intent?,
        activeThreadRef: GoatThreadRef?,
        threadKeyResolver: (environmentId: String, threadId: String) -> String,
        draftStore: ThreadDraftStore?,
        mimeResolver: (Uri) -> String? = { uri ->
            runCatching { context.contentResolver.getType(uri) }.getOrNull()
        },
        metadataResolver: (Uri) -> Pair<String, Long> = { uri ->
            queryUriNameAndSize(context, uri)
        },
    ): RouteDestination {
        val validated = inspectIntent(context, intent, mimeResolver, metadataResolver) ?: return RouteDestination.REJECTED
        if (validated.text.isEmpty() && validated.attachments.isEmpty()) {
            // No screen opens for this share, so nothing else can say why.
            if (validated.warnings.isNotEmpty()) Toast.makeText(context, validated.warnings.joinToString(" "), Toast.LENGTH_LONG).show()
            return RouteDestination.REJECTED
        }

        if (activeThreadRef != null &&
            activeThreadRef.environmentId.isNotBlank() &&
            activeThreadRef.threadId.isNotBlank() &&
            draftStore != null
        ) {
            return deliverToActiveThread(context, activeThreadRef, threadKeyResolver, draftStore, validated)
        }

        validated.attachments.forEach { DurableAttachmentCopies.start(context, it.uri.toString(), it.name) }
        val sanitizedIntent = buildSanitizedNewTaskIntent(validated)
        val ingested = IncomingShareIntentInbox.ingestIntent(context, sanitizedIntent, warnings = validated.warnings)
        return if (ingested != null) RouteDestination.NEW_TASK_SHEET else RouteDestination.REJECTED
    }

    /**
     * Off-main-thread share intent router for `MainActivity.onCreate` / `onNewIntent`.
     * Runs all ContentResolver queries and file-length lookups on [ioDispatcher] and dispatches UI side
     * effects (`Toast`) on [mainDispatcher] so sharing multiple cloud files never triggers an ANR.
     */
    suspend fun routeShareIntentAsync(
        context: Context,
        intent: Intent?,
        activeThreadRef: GoatThreadRef?,
        threadKeyResolver: (environmentId: String, threadId: String) -> String,
        draftStore: ThreadDraftStore?,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        mainDispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
        mimeResolver: (Uri) -> String? = { uri ->
            runCatching { context.contentResolver.getType(uri) }.getOrNull()
        },
        metadataResolver: suspend (Uri) -> Pair<String, Long> = { uri ->
            queryUriNameAndSizeAsync(context, uri, ioDispatcher)
        },
    ): RouteDestination {
        val validated = inspectIntentAsync(context, intent, ioDispatcher, mimeResolver, metadataResolver)
            ?: return RouteDestination.REJECTED
        if (validated.text.isEmpty() && validated.attachments.isEmpty()) {
            if (validated.warnings.isNotEmpty()) {
                withContext(mainDispatcher) {
                    Toast.makeText(context, validated.warnings.joinToString(" "), Toast.LENGTH_LONG).show()
                }
            }
            return RouteDestination.REJECTED
        }
        if (activeThreadRef != null &&
            activeThreadRef.environmentId.isNotBlank() &&
            activeThreadRef.threadId.isNotBlank() &&
            draftStore != null
        ) {
            return deliverToActiveThread(context, activeThreadRef, threadKeyResolver, draftStore, validated)
        }
        validated.attachments.forEach { DurableAttachmentCopies.start(context, it.uri.toString(), it.name) }
        val sanitizedIntent = buildSanitizedNewTaskIntent(validated)
        val ingested = withContext(ioDispatcher) {
            IncomingShareIntentInbox.ingestIntent(context, sanitizedIntent, warnings = validated.warnings)
        }
        return if (ingested != null) RouteDestination.NEW_TASK_SHEET else RouteDestination.REJECTED
    }

    private fun deliverToActiveThread(
        context: Context,
        activeThreadRef: GoatThreadRef,
        threadKeyResolver: (environmentId: String, threadId: String) -> String,
        draftStore: ThreadDraftStore,
        validated: ValidatedIncomingShare,
    ): RouteDestination {
        val threadKey = threadKeyResolver(activeThreadRef.environmentId, activeThreadRef.threadId)
        val overflowDropped = applyToThreadDraftStore(threadKey, validated, draftStore)
        DurableAttachmentCopies.copyInto(context, threadKey, validated.attachments, draftStore)
        val allWarnings = buildList {
            addAll(validated.warnings)
            if (overflowDropped > 0) {
                add(ComposerAttachText.Res(R.string.a8_composer_err_max_attachments, MAX_COMPOSER_ATTACHMENTS).resolve(context.resources))
            }
        }
        if (allWarnings.isNotEmpty()) {
            ThreadShareComposerBridge.recordNotice(threadKey, allWarnings.joinToString(" "))
        }
        return RouteDestination.ACTIVE_THREAD_COMPOSER
    }

    fun applyToThreadDraftStore(
        threadKey: String,
        share: ValidatedIncomingShare,
        draftStore: ThreadDraftStore,
    ): Int {
        var droppedOverflow = 0
        draftStore.mutate(threadKey) { current ->
            var seq = current.nextAttachmentSeq
            val remainingSlots = (MAX_COMPOSER_ATTACHMENTS - current.attachments.size).coerceAtLeast(0)
            val admitted = share.attachments.take(remainingSlots)
            droppedOverflow = (share.attachments.size - admitted.size).coerceAtLeast(0)
            val newAttachments = admitted.map { att ->
                val isImage = att.mimeType?.startsWith("image/", ignoreCase = true) == true
                ComposerAttachment(
                    id = "share-att-${seq++}",
                    name = att.name,
                    kind = if (isImage) AttachmentKind.IMAGE else AttachmentKind.FILE,
                    sizeLabel = formatShareSize(att.sizeBytes),
                    uriString = att.uri.toString(),
                    mimeType = att.mimeType,
                    sizeBytes = att.sizeBytes,
                )
            }
            val mergedText = when {
                share.text.isBlank() -> current.draftText
                current.draftText.isBlank() -> share.text
                else -> "${current.draftText}\n${share.text}"
            }
            current.copy(
                draftText = mergedText,
                attachments = current.attachments + newAttachments,
                nextAttachmentSeq = seq,
                draftRevision = current.draftRevision + 1L,
            )
        }
        return droppedOverflow
    }

    internal fun buildSanitizedNewTaskIntent(share: ValidatedIncomingShare): Intent {
        val uris = ArrayList<Uri>(share.attachments.map { it.uri })
        val single = uris.size <= 1
        val action = if (single) Intent.ACTION_SEND else Intent.ACTION_SEND_MULTIPLE
        val distinctConcreteMimes = share.attachments
            .mapNotNull { it.mimeType?.takeIf { mime -> mime.isNotBlank() && mime != "*/*" && !mime.endsWith("/*") } }
            .distinct()
        return Intent(action).apply {
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            type = when {
                share.attachments.isEmpty() -> "text/plain"
                // Preserve exact concrete MIME only when every attachment shares the same concrete type;
                // otherwise use "*/*" so IncomingShareIntentInbox resolves each URI via ContentResolver.
                distinctConcreteMimes.size == 1 && share.attachments.all { it.mimeType == distinctConcreteMimes[0] } ->
                    distinctConcreteMimes[0]
                else -> "*/*"
            }
            if (share.text.isNotEmpty()) {
                putExtra(Intent.EXTRA_TEXT, share.text)
            }
            if (single && uris.size == 1) {
                putExtra(Intent.EXTRA_STREAM, uris[0])
            } else if (uris.size > 1) {
                putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
            }
            clipData = null
        }
    }

    internal fun isAllowedExternalContentUri(context: Context, uri: Uri): Boolean {
        if (!uri.scheme.equals("content", ignoreCase = true)) return false
        val authority = uri.authority?.trim().orEmpty()
        if (authority.isEmpty() || authority.contains('@') || authority.any { it.isISOControl() || it.isWhitespace() }) {
            return false
        }
        val rawStr = uri.toString()
        if (rawStr.contains('\u0000')) return false
        val decodedPath = runCatching { Uri.decode(uri.encodedPath.orEmpty()) }.getOrDefault("")
        if (decodedPath.contains('\u0000') || decodedPath.split('/').any { it == ".." }) return false

        val pkg = context.packageName.trim()
        if (pkg.isNotEmpty()) {
            val lowerAuth = authority.lowercase(Locale.US)
            val lowerPkg = pkg.lowercase(Locale.US)
            if (lowerAuth == lowerPkg || lowerAuth.startsWith("$lowerPkg.")) {
                return false
            }
        }
        return true
    }

    internal fun normalizeMime(raw: String?): String? {
        val base = raw?.substringBefore(';')?.trim()?.lowercase(Locale.US)?.takeIf { it.isNotEmpty() } ?: return null
        if (base == "*/*" || base.endsWith("/*")) return base
        return base.takeIf { MIME_TOKEN_REGEX.matches(it) }
    }

    internal fun isAllowedMimeType(normalizedMime: String): Boolean {
        if (normalizedMime in BLOCKED_MIME_TYPES) return false
        if (normalizedMime == "*/*" || normalizedMime.endsWith("/*")) return true
        return MIME_TOKEN_REGEX.matches(normalizedMime)
    }

    private fun sanitizeSharedText(raw: String?): String {
        if (raw.isNullOrEmpty()) return ""
        val sb = StringBuilder(raw.length)
        for (ch in raw) {
            if (ch == '\u0000') continue
            if (ch.isISOControl() && ch != '\n' && ch != '\t' && ch != '\r') continue
            sb.append(ch)
        }
        return sb.toString().replace("\r\n", "\n").replace('\r', '\n').trim()
    }

    private fun isUnsafeStandaloneScheme(text: String): Boolean {
        val trimmed = text.trim()
        if (trimmed.isEmpty() || trimmed.any { it.isWhitespace() }) return false
        val lower = trimmed.lowercase(Locale.US)
        return UNSAFE_TEXT_SCHEMES.any { lower.startsWith(it) }
    }

    private fun sanitizeFilename(raw: String): String {
        val cleaned = raw
            .replace('\\', '/')
            .substringAfterLast('/')
            .filterNot { it == '\u0000' || it.isISOControl() }
            .trim()
        return if (cleaned.isEmpty() || cleaned == "." || cleaned == "..") "shared-file" else cleaned.take(180)
    }

    private fun formatShareSize(sizeBytes: Long): String = when {
        sizeBytes <= 0L -> ""
        sizeBytes < 1024L -> "${sizeBytes} B"
        sizeBytes < 1024L * 1024L -> "${(sizeBytes / 1024L).coerceAtLeast(1L)} KB"
        else -> String.format(Locale.US, "%.1f MB", sizeBytes.toDouble() / (1024.0 * 1024.0))
    }

    private fun isBlockedFilenameExtension(filename: String): Boolean {
        val ext = filename.substringAfterLast('.', missingDelimiterValue = "").lowercase(Locale.US)
        return ext.isNotEmpty() && ext in BLOCKED_EXTENSIONS
    }

    private fun extractSharedUris(action: String, intent: Intent): List<Uri> {
        val uris = ArrayList<Uri>()
        val maxScan = MAX_ATTACHMENTS * 4
        if (action == Intent.ACTION_SEND) {
            extractParcelableUri(intent, Intent.EXTRA_STREAM)?.let(uris::add)
        } else {
            extractParcelableUriList(intent, Intent.EXTRA_STREAM).take(maxScan).forEach(uris::add)
        }
        val clip = intent.clipData
        if (uris.isEmpty() && clip != null) {
            val scanCount = clip.itemCount.coerceAtMost(maxScan)
            for (i in 0 until scanCount) {
                clip.getItemAt(i)?.uri?.let(uris::add)
            }
        }
        return uris
    }

    @Suppress("DEPRECATION")
    private fun extractParcelableUri(intent: Intent, key: String): Uri? = readExtra {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(key, Uri::class.java)
        } else {
            intent.getParcelableExtra(key)
        }
    }

    @Suppress("DEPRECATION")
    private fun extractParcelableUriList(intent: Intent, key: String): List<Uri> = readExtra {
        val shared: List<Any?>? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayListExtra(key, Uri::class.java)
        } else {
            intent.getParcelableArrayListExtra<android.os.Parcelable>(key)
        }
        shared?.filterIsInstance<Uri>()
    }.orEmpty()

    /** Another app fills these. Reading them throws for a class this app does not have (BadParcelableException) or a value of another type. */
    private inline fun <T : Any> readExtra(read: () -> T?): T? = try {
        read()
    } catch (_: RuntimeException) {
        null
    }

    private fun queryCursorNameAndSize(context: Context, uri: Uri): Pair<String?, Long> {
        var displayName: String? = null
        var sizeBytes = 0L
        runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val nameIdx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val sizeIdx = cursor.getColumnIndex(OpenableColumns.SIZE)
                    if (nameIdx >= 0) displayName = cursor.getString(nameIdx)?.trim()?.takeIf { it.isNotEmpty() }
                    if (sizeIdx >= 0 && !cursor.isNull(sizeIdx)) sizeBytes = cursor.getLong(sizeIdx).coerceAtLeast(0L)
                }
            }
        }
        return displayName to sizeBytes
    }

    private fun queryUriNameAndSize(context: Context, uri: Uri): Pair<String, Long> {
        val (displayName, queriedSize) = queryCursorNameAndSize(context, uri)
        val sizeBytes = if (queriedSize > 0L) queriedSize else DurableAttachmentCopies.lengthOf(context, uri)
        val fallbackName = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() } ?: "shared-file"
        return (displayName ?: fallbackName) to sizeBytes
    }

    private suspend fun queryUriNameAndSizeAsync(
        context: Context,
        uri: Uri,
        ioDispatcher: CoroutineDispatcher,
    ): Pair<String, Long> = withContext(ioDispatcher) {
        val (displayName, queriedSize) = queryCursorNameAndSize(context, uri)
        val sizeBytes = if (queriedSize > 0L) queriedSize else DurableAttachmentCopies.lengthOfSuspend(context, uri, ioDispatcher)
        val fallbackName = uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() } ?: "shared-file"
        (displayName ?: fallbackName) to sizeBytes
    }
}
