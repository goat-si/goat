package si.goat.mobile.features.threads

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.bots.string

/** Mirrors ComposerModelControl's catalog label, reported model, then unselected state. */
internal class LiveThreadModels(
    private val catalog: LiveGoatCoreClientUsageAndCatalog,
    private val threads: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
) {
    private val selected = ConcurrentHashMap<String, ComposerSelection>()
    // A second local change must not slip between an outbox entry's model change and send_input.
    private val deliveries = ConcurrentHashMap<String, Mutex>()
    fun delivery(id: String) = deliveries.getOrPut(id) { Mutex() }
    private val versions = ConcurrentHashMap<String, Long>()

    @Synchronized
    fun card(key: String, card: JSONObject) {
        val engine = card.optJSONObject("engine") ?: return
        val seq = card.optLong("appliedSeq", 0)
        if (seq > 0 && seq < (versions[key] ?: 0L)) return
        if (seq > 0) versions[key] = seq
        apply(key, engine)
    }

    fun current(key: String): ComposerSelection = selected[key] ?: ComposerSelection()

    fun clearEnvironment(id: String) {
        (selected.keys + versions.keys).filter { it.startsWith("$id::") }.forEach(::remove)
        providers(id)
    }

    fun remove(key: String) {
        versions.remove(key)
        update(key, ComposerSelection())
    }

    @Synchronized
    fun providers(id: String) {
        val models = catalog.availableModels(id)
        for (key in (threads.keys + selected.keys)) {
            if (!key.startsWith("$id::")) continue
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

    @Synchronized
    fun apply(key: String, engine: JSONObject) {
        val selection = engine.optJSONObject("modelSelection")
        val mode = when (engine.string("interactionMode")) {
            "plan" -> "Plan"
            "default" -> "Code"
            else -> null
        }
        if (selection == null) {
            if (mode != null) update(key, current(key).copy(mode = mode))
            return
        }
        val instance = selection.string("instanceId") ?: return
        val slug = selection.string("model") ?: return
        val env = HostScopedThreadId.parse(key).environmentId
        val option = ComposerModelOption.resolve(
            models = catalog.availableModels(env),
            modelId = slug,
            providerInstanceId = instance,
        )
        val options = selection.optJSONArray("options")
        val effort = (0 until (options?.length() ?: 0)).firstNotNullOfOrNull { i ->
            options?.optJSONObject(i)?.takeIf { it.string("id") == "reasoningEffort" }?.string("value")
        }.orEmpty().replaceFirstChar { it.uppercaseChar() }
        update(key, ComposerSelection(slug, option?.label ?: slug, effort, mode ?: current(key).mode, instance))
    }

    @Synchronized
    fun line(key: String, line: JSONObject) {
        val seq = line.optLong("seq", 0)
        if (seq <= (versions[key] ?: 0L)) return
        versions[key] = seq
        when (line.string("type")) {
            "thread.created" -> line.optJSONObject("engine")?.let { apply(key, it) }
            "thread.changed", "provider.switched" -> apply(key, line)
        }
    }
}
