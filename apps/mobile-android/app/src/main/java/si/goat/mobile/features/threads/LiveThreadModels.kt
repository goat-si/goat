package si.goat.mobile.features.threads

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.usage.ModelSwitchOptionsSanitizer

/** Mirrors ComposerModelControl's catalog label, reported model, then unselected state. */
internal class LiveThreadModels(
    private val catalog: LiveGoatCoreClientUsageAndCatalog,
    private val threads: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    private val wireNodeIdResolver: (String) -> String? = { null },
) {
    private data class PendingLocalSwitch(
        val token: Long,
        val desired: ComposerSelection,
        val previous: ComposerSelection,
        val lastHostSelection: ComposerSelection,
        val baselineSeq: Long,
        val inFlight: Boolean,
        val confirmedAtMs: Long,
    )

    private val selected = ConcurrentHashMap<String, ComposerSelection>()
    // A second local change must not slip between an outbox entry's model change and send_input.
    private val deliveries = ConcurrentHashMap<String, Mutex>()
    fun delivery(id: String) = deliveries.getOrPut(id) { Mutex() }
    private val versions = ConcurrentHashMap<String, Long>()
    private val pendingSwitches = ConcurrentHashMap<String, PendingLocalSwitch>()
    private val nextSwitchToken = AtomicLong(0L)

    /** Begins an optimistic local model switch so concurrent pre-write refreshes cannot snap it back. */
    @Synchronized
    fun beginLocalSwitch(key: String, desired: ComposerSelection): Long {
        val token = nextSwitchToken.incrementAndGet()
        val prev = current(key)
        val rollbackTarget = pendingSwitches[key]?.lastHostSelection ?: prev
        val baseline = versions[key] ?: 0L
        val resolvedDesired = resolveDisplayLabel(key, desired)
        pendingSwitches[key] = PendingLocalSwitch(
            token = token,
            desired = resolvedDesired,
            previous = prev,
            lastHostSelection = rollbackTarget,
            baselineSeq = baseline,
            inFlight = true,
            confirmedAtMs = 0L,
        )
        update(key, resolvedDesired)
        return token
    }

    /** Marks a local switch confirmed by `change_thread` while guarding against stale pre-echo cards. */
    @Synchronized
    fun confirmLocalSwitch(key: String, token: Long, appliedParams: JSONObject) {
        val pending = pendingSwitches[key]
        if (pending != null && pending.token != token) return
        val next = parseEngineSelection(key, appliedParams, fallback = pending?.desired ?: current(key))
            ?: pending?.desired
            ?: return
        val baseline = pending?.baselineSeq ?: (versions[key] ?: 0L)
        val prev = pending?.previous ?: current(key)
        pendingSwitches[key] = PendingLocalSwitch(
            token = token,
            desired = next,
            previous = prev,
            lastHostSelection = pending?.lastHostSelection ?: prev,
            baselineSeq = baseline,
            inFlight = false,
            confirmedAtMs = clockMs(),
        )
        update(key, next)
    }

    /** Reverts an optimistic switch if `change_thread` failed or was cancelled before committing. */
    @Synchronized
    fun rollbackLocalSwitch(key: String, token: Long) {
        val pending = pendingSwitches[key] ?: return
        if (pending.token != token) return
        pendingSwitches.remove(key)
        update(key, pending.lastHostSelection)
    }

    @Synchronized
    fun card(key: String, card: JSONObject, isSaved: Boolean = false) {
        ThreadCardStateStore.recordCard(key, card, isSaved)
        val queueState = ServerQueueAndHoldStore.recordCard(key, card)
        if (queueState.queuedInputs.isNotEmpty() || card.has("queuedInputs")) {
            syncServerQueueToThreadFlow(key, queueState.queuedInputs)
        }
        val engine = card.optJSONObject("engine") ?: return
        val seq = card.optLong("appliedSeq", 0)
        val currentVersion = versions[key] ?: 0L
        if (seq > 0 && seq < currentVersion) return
        val incoming = parseEngineSelection(key, engine, fallback = current(key)) ?: return
        if (!shouldAcceptHostUpdate(key, incoming, seq)) return
        if (seq > 0) versions[key] = seq
        update(key, incoming)
    }

    fun current(key: String): ComposerSelection = selected[key] ?: ComposerSelection()

    fun clearEnvironment(id: String) {
        ServerQueueAndHoldStore.clearEnvironment(id)
        (selected.keys + versions.keys + pendingSwitches.keys).filter { it.startsWith("$id::") }.forEach(::remove)
        providers(id)
    }

    fun remove(key: String) {
        ThreadCardStateStore.remove(key)
        ServerQueueAndHoldStore.remove(key)
        versions.remove(key)
        pendingSwitches.remove(key)
        update(key, ComposerSelection())
    }

    private fun syncServerQueueToThreadFlow(key: String, serverQueued: List<OutboxMessageItem>) {
        threads[key]?.update { current ->
            if (current == null) {
                null
            } else {
                val localOnly = current.outbox.filterNot {
                    si.goat.mobile.features.threads.detail.ThreadControlCoordinator.isServerQueuedInputId(it.id)
                }
                val merged = ServerQueueAndHoldStore.mergeOutbox(serverQueued, localOnly)
                if (merged == current.outbox) current else current.copy(outbox = merged)
            }
        }
    }

    @Synchronized
    fun providers(id: String) {
        val models = catalog.availableModels(id)
        for (key in (threads.keys + selected.keys)) {
            val env = HostScopedThreadId.parse(key).environmentId
            if (env != id && wireNodeIdResolver(env) != id) continue
            val current = current(key)
            val label = ComposerModelOption.resolve(
                models = models,
                modelId = current.modelId,
                providerInstanceId = current.providerInstanceId,
            )?.label ?: current.modelId
            if (current.modelId.isNotBlank()) update(key, current.copy(modelLabel = label))
            threads[key]?.update { it?.copy(availableModels = models) }
        }
    }

    private fun update(key: String, selection: ComposerSelection) {
        if (selection.modelId.isEmpty()) selected.remove(key) else selected[key] = selection
        threads[key]?.update { it?.copy(composerSelection = selection, modelLabel = selection.modelLabel) }
    }

    /** Applies an outbox-dispatched `change_thread` commit while keeping pending-switch guards consistent. */
    @Synchronized
    fun applyConfirmedOutboxSwitch(key: String, appliedParams: JSONObject) {
        val token = nextSwitchToken.incrementAndGet()
        val prev = current(key)
        val next = parseEngineSelection(key, appliedParams, fallback = prev) ?: return
        val baseline = versions[key] ?: 0L
        pendingSwitches[key] = PendingLocalSwitch(
            token = token,
            desired = next,
            previous = prev,
            lastHostSelection = pendingSwitches[key]?.lastHostSelection ?: prev,
            baselineSeq = baseline,
            inFlight = false,
            confirmedAtMs = clockMs(),
        )
        update(key, next)
    }

    @Synchronized
    fun apply(key: String, engine: JSONObject) {
        val parsed = parseEngineSelection(key, engine, fallback = current(key)) ?: return
        update(key, parsed)
    }

    @Synchronized
    fun line(key: String, line: JSONObject) {
        ThreadCardStateStore.recordLine(key, line)
        if (ServerQueueAndHoldStore.applyLiveLine(key, line)) {
            syncServerQueueToThreadFlow(key, ServerQueueAndHoldStore.serverQueuedFor(key))
        }
        val seq = line.optLong("seq", 0)
        if (seq <= (versions[key] ?: 0L)) return
        val payload = when (line.string("type")) {
            "thread.created" -> line.optJSONObject("engine")
            "thread.changed", "provider.switched" -> line
            else -> null
        } ?: return
        val incoming = parseEngineSelection(key, payload, fallback = current(key)) ?: return
        if (!shouldAcceptHostUpdate(key, incoming, seq)) return
        versions[key] = seq
        update(key, incoming)
    }

    private fun shouldAcceptHostUpdate(
        key: String,
        incoming: ComposerSelection,
        seq: Long,
    ): Boolean {
        val pending = pendingSwitches[key] ?: return true
        if (pending.inFlight) {
            if (seq > 0L || (versions[key] ?: 0L) == 0L) {
                pendingSwitches[key] = pending.copy(lastHostSelection = incoming)
            }
            return false
        }
        // Any committed `change_thread` advances seq > baselineSeq; never clear pending or snap back on pre-write frames.
        if (seq == 0L || seq <= pending.baselineSeq) {
            return false
        }
        if (matchesSelectionIdentity(incoming, pending.desired)) {
            pendingSwitches.remove(key)
            return true
        }
        val withinGrace = (clockMs() - pending.confirmedAtMs) in 0L..CONFIRM_ECHO_GRACE_MS
        if (withinGrace && matchesSelectionIdentity(incoming, pending.previous)) {
            return false
        }
        pendingSwitches.remove(key)
        return true
    }

    private fun matchesSelectionIdentity(a: ComposerSelection, b: ComposerSelection): Boolean {
        if (a.modelId != b.modelId) return false
        val pa = a.providerInstanceId?.trim().orEmpty()
        val pb = b.providerInstanceId?.trim().orEmpty()
        if (pa.isNotEmpty() && pb.isNotEmpty() && pa != pb) return false
        if (!a.effort.trim().equals(b.effort.trim(), ignoreCase = true)) return false
        val ma = a.mode.trim()
        val mb = b.mode.trim()
        if (ma.isNotEmpty() && mb.isNotEmpty() && !ma.equals(mb, ignoreCase = true)) return false
        val ra = ComposerRuntimeMode.fromRaw(a.runtimeMode)
        val rb = ComposerRuntimeMode.fromRaw(b.runtimeMode)
        if (ra != null && rb != null && ra != rb) return false
        if (a.optionSelections != b.optionSelections) return false
        return true
    }

    private fun parseEngineSelection(
        key: String,
        engine: JSONObject,
        fallback: ComposerSelection,
    ): ComposerSelection? {
        val selection = engine.optJSONObject("modelSelection")
        val mode = when (engine.string("interactionMode")) {
            "plan" -> "Plan"
            "default" -> "Code"
            else -> null
        }
        val runtimeMode = ComposerRuntimeMode.canonicalLabel(engine.string("runtimeMode"))
        if (selection == null) {
            return if (mode != null || runtimeMode != null) {
                fallback.copy(
                    mode = mode ?: fallback.mode,
                    runtimeMode = runtimeMode ?: fallback.runtimeMode,
                )
            } else {
                null
            }
        }
        val instance = selection.string("instanceId")
            ?: engine.string("providerInstanceId")
            ?: return null
        val slug = selection.string("model") ?: return null
        val env = HostScopedThreadId.parse(key).environmentId
        val wireEnv = wireNodeIdResolver(env)
        val models = catalog.availableModels(env).ifEmpty {
            wireEnv?.let(catalog::availableModels).orEmpty()
        }
        val option = ComposerModelOption.resolve(
            models = models,
            modelId = slug,
            providerInstanceId = instance,
        )
        val descriptors = catalog.descriptorsFor(env, instance, slug, fallbackEnvId = wireEnv)
        val rawOptions = selection.optJSONArray("options")
        val effort = ModelSwitchOptionsSanitizer.extractReasoningEffortLabel(
            options = rawOptions,
            descriptorRecord = descriptors,
        )
        val allOptions = ModelSwitchOptionsSanitizer.extractAllOptionSelections(rawOptions)
        val resolvedMode = when {
            mode != null -> mode
            (allOptions["fastMode"] as? ComposerOptionValue.Flag)?.value == true -> "Fast"
            (allOptions["fastMode"] as? ComposerOptionValue.Flag)?.value == false ||
                fallback.mode.equals("Fast", ignoreCase = true) -> "Standard"
            else -> fallback.mode
        }
        return ComposerSelection(
            modelId = slug,
            modelLabel = option?.label ?: slug,
            effort = effort,
            mode = resolvedMode,
            providerInstanceId = instance,
            runtimeMode = runtimeMode ?: fallback.runtimeMode,
            optionSelections = allOptions,
        )
    }

    private fun resolveDisplayLabel(key: String, selection: ComposerSelection): ComposerSelection {
        if (selection.modelId.isBlank()) return selection
        val env = HostScopedThreadId.parse(key).environmentId
        val models = catalog.availableModels(env).ifEmpty {
            wireNodeIdResolver(env)?.let(catalog::availableModels).orEmpty()
        }
        val label = ComposerModelOption.resolve(
            models = models,
            modelId = selection.modelId,
            providerInstanceId = selection.providerInstanceId,
        )?.label ?: selection.modelLabel.ifBlank { selection.modelId }
        return selection.copy(modelLabel = label)
    }

    private companion object {
        const val CONFIRM_ECHO_GRACE_MS: Long = 10_000L
    }
}
