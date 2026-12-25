package si.goat.mobile.features.threads.newtask

import android.content.SharedPreferences
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.NewTaskContextWireCodec
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.usage.ModelSwitchOptionsSanitizer
import si.goat.mobile.core.models.NewTaskInteractionMode
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.navigation.GoatThreadRef

/**
 * Where new-thread drafts outlive the process (RN persists composer drafts and hydrates them on launch,
 * state/use-composer-drafts.ts:976-1053). Saved drafts come back with their order; [order] is the save sequence.
 */
interface NewTaskDraftPersistence {
    fun load(): List<Pair<NewTaskDraftState, Long>>

    fun save(draft: NewTaskDraftState, order: Long)

    fun remove(requestId: String)

    /** Returns once everything saved so far would survive the process being killed. */
    fun flush() = Unit

    /** Keeps drafts in memory only (previews and tests that do not care). */
    object None : NewTaskDraftPersistence {
        override fun load(): List<Pair<NewTaskDraftState, Long>> = emptyList()
        override fun save(draft: NewTaskDraftState, order: Long) = Unit
        override fun remove(requestId: String) = Unit
    }
}

/** The draft content that is saved: loads, in-flight work and refusals start over in a new process. */
internal fun NewTaskDraftState.persistable(): NewTaskDraftState = copy(
    models = NewTaskLoad.Idle,
    modelsFor = null,
    branches = NewTaskLoad.Idle,
    branchesFor = null,
    submitting = false,
    readingImages = 0,
    branchCheckout = null,
    fleetOpen = null,
    branchSearch = null,
    startResult = startResult as? NewTaskStartOutcome.Started,
)

/** One JSON value per draft under `draft:<requestId>`; an unreadable entry is dropped. */
class SharedPreferencesNewTaskDraftPersistence(private val prefs: SharedPreferences) : NewTaskDraftPersistence {
    override fun load(): List<Pair<NewTaskDraftState, Long>> {
        val broken = ArrayList<String>()
        val drafts = prefs.all.mapNotNull { (key, value) ->
            if (!key.startsWith(PREFIX)) return@mapNotNull null
            runCatching { decode(JSONObject(value as String)) }.getOrElse { broken += key; null }
        }
        if (broken.isNotEmpty()) prefs.edit().apply { broken.forEach(::remove) }.apply()
        return drafts.sortedBy { it.second }
    }

    override fun save(draft: NewTaskDraftState, order: Long) {
        prefs.edit().putString(PREFIX + draft.requestId, encode(draft, order).toString()).apply()
    }

    override fun remove(requestId: String) {
        prefs.edit().remove(PREFIX + requestId).apply()
    }

    // commit() also waits for the writes apply() started.
    @Suppress("ApplySharedPref")
    override fun flush() {
        prefs.edit().commit()
    }

    private fun encode(draft: NewTaskDraftState, order: Long) = JSONObject().apply {
        put("requestId", draft.requestId)
        put("commandId", draft.commandId)
        put("order", order)
        draft.project?.let { put("environmentId", it.environmentId); put("projectId", it.projectId) }
        put("workspaceMode", draft.workspaceMode.name)
        putOpt("selectedBranch", draft.selectedBranch)
        putOpt("worktreePath", draft.worktreePath)
        put("startFromOrigin", draft.startFromOrigin)
        put("workspaceChosen", draft.workspaceChosen)
        put("startFromOriginChosen", draft.startFromOriginChosen)
        put("selectionChosen", draft.selectionChosen)
        putOpt("pullRequestReference", draft.pullRequestReference)
        draft.selection?.let {
            put("selection", JSONObject().put("modelId", it.modelId).put("modelLabel", it.modelLabel).put("effort", it.effort).put("mode", it.mode).putOpt("providerInstanceId", it.providerInstanceId).put("options", encodeOptions(it.optionSelections)))
        }
        put("text", draft.text)
        put("runtimeMode", draft.runtimeMode.wire)
        put("interactionMode", draft.interactionMode.wire)
        put(
            "attachments",
            JSONArray(
                draft.attachments.map {
                    JSONObject()
                        .put("id", it.id)
                        .put("name", it.name)
                        .put("kind", it.kind.name)
                        .put("size", it.sizeLabel)
                        .putOpt("uriString", it.uriString)
                        .putOpt("mimeType", it.mimeType)
                        .apply { it.sizeBytes?.let { bytes -> put("sizeBytes", bytes) } }
                },
            ),
        )
        put("nextAttachmentSeq", draft.nextAttachmentSeq)
        draft.pendingNotice?.let {
            put(
                "notice",
                JSONObject().put("hidden", it.hiddenCharacters).putOpt("provider", it.provider).putOpt("model", it.model)
                    .putOpt("pullRequest", it.pullRequestUnavailable).put("modelUnavailable", it.modelUnavailable),
            )
        }
        putOpt("deliveryError", draft.deliveryError)
        draft.queued?.let {
            put(
                "queued",
                JSONObject().put("at", it.queuedAtMs).put("modelId", it.modelId).put("failedUploads", it.failedUploads),
            )
        }
        draft.sent?.let { put("sent", JSONObject().put("at", it.atMs).putOpt("params", it.params)) }
        put("startKey", draft.startKey)
        if (draft.contextRecords.isNotEmpty()) put("contextRecords", NewTaskContextWireCodec.encodeContextRecordsJson(draft.contextRecords))
        (draft.startResult as? NewTaskStartOutcome.Started)?.let {
            put("started", JSONObject().put("environmentId", it.thread.environmentId).put("threadId", it.thread.threadId))
        }
    }

    private fun encodeOptions(options: Map<String, ComposerOptionValue>) =
        JSONArray(options.map { (id, value) -> JSONObject().put("id", id).put("value", value.toWireValue()) })

    private fun JSONObject.optText(key: String): String? = if (has(key) && !isNull(key)) getString(key) else null

    private fun decode(json: JSONObject): Pair<NewTaskDraftState, Long> {
        val environmentId = json.optText("environmentId")
        val projectId = json.optText("projectId")
        val sent = json.optJSONObject("sent")?.let { NewTaskSentStart(it.getLong("at"), it.optText("params")) }
        // Earlier versions sent a folder as a project. A host only ever refused that, so the draft is as good as unsent.
        val isRefusedFolderStart = sent?.params?.let { runCatching { isStartLocationId(JSONObject(it).optString("projectId")) }.getOrDefault(false) } == true
        val draft = NewTaskDraftState(
            requestId = json.getString("requestId"),
            commandId = json.optText("commandId") ?: java.util.UUID.randomUUID().toString(),
            project = if (environmentId != null && projectId != null) NewTaskProjectRef(environmentId, projectId) else null,
            workspaceMode = NewTaskWorkspaceMode.valueOf(json.getString("workspaceMode")),
            selectedBranch = json.optText("selectedBranch"),
            worktreePath = json.optText("worktreePath"),
            startFromOrigin = json.getBoolean("startFromOrigin"),
            // A draft of an earlier version was Local without anyone choosing it; what differs from that, or was sent, was chosen.
            workspaceChosen = json.optBoolean("workspaceChosen", json.getString("workspaceMode") != NewTaskWorkspaceMode.LOCAL.name || json.has("queued") || json.has("sent")),
            startFromOriginChosen = json.optBoolean("startFromOriginChosen", json.getBoolean("startFromOrigin") || json.has("queued") || json.has("sent")),
            selectionChosen = json.optBoolean("selectionChosen", true),
            pullRequestReference = json.optText("pullRequestReference"),
            selection = json.optJSONObject("selection")?.let {
                ComposerSelection(
                    it.getString("modelId"), it.getString("modelLabel"), it.getString("effort"), it.getString("mode"), providerInstanceId = it.optText("providerInstanceId"),
                    optionSelections = ModelSwitchOptionsSanitizer.extractAllOptionSelections(it.optJSONArray("options")),
                )
            },
            text = json.getString("text"),
            runtimeMode = NewTaskRuntimeMode.fromWire(json.optText("runtimeMode")),
            interactionMode = NewTaskInteractionMode.fromWire(json.optText("interactionMode")),
            attachments = json.getJSONArray("attachments").let { array ->
                (0 until array.length()).map { index ->
                    val item = array.getJSONObject(index)
                    ComposerAttachment(
                        id = item.getString("id"),
                        name = item.getString("name"),
                        kind = AttachmentKind.valueOf(item.getString("kind")),
                        sizeLabel = item.getString("size"),
                        uriString = item.optText("uriString"),
                        mimeType = item.optText("mimeType"),
                        sizeBytes = if (item.has("sizeBytes") && !item.isNull("sizeBytes")) item.getLong("sizeBytes") else null,
                    )
                }
            },
            nextAttachmentSeq = json.getInt("nextAttachmentSeq"),
            pendingNotice = json.optJSONObject("notice")?.let {
                PendingPromptNotice(
                    hiddenCharacters = it.getInt("hidden"),
                    provider = it.optText("provider"),
                    model = it.optText("model"),
                    pullRequestUnavailable = if (it.has("pullRequest")) it.getInt("pullRequest") else null,
                    modelUnavailable = it.getBoolean("modelUnavailable"),
                )
            },
            deliveryError = json.optText("deliveryError"),
            queued = json.optJSONObject("queued")?.let {
                NewTaskQueuedStart(
                    queuedAtMs = it.getLong("at"),
                    modelId = it.getString("modelId"),
                    failedUploads = it.optInt("failedUploads", 0),
                )
            },
            sent = sent.takeUnless { isRefusedFolderStart },
            startKey = if (isRefusedFolderStart) java.util.UUID.randomUUID().toString() else json.optText("startKey") ?: json.getString("requestId"),
            contextRecords = NewTaskContextWireCodec.decodeContextRecordsJson(json.optJSONArray("contextRecords")),
            startResult = json.optJSONObject("started")?.let {
                NewTaskStartOutcome.Started(GoatThreadRef(it.getString("environmentId"), it.getString("threadId")))
            },
        )
        return draft to json.getLong("order")
    }

    private companion object {
        const val PREFIX = "draft:"
    }
}
