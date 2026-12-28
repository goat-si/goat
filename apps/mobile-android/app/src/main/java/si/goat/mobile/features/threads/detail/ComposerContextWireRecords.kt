package si.goat.mobile.features.threads.detail

import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext

/** Origin machine for a remote `@thread` context record (`crates/goat2-contracts/src/context.rs:88-96`). */
data class ComposerMachineRef(
    val nodeId: String,
    val name: String,
)

/**
 * Canonical Rust `ComposerContextRecord` wire union (`crates/goat2-contracts/src/context.rs:19-111`):
 * `tab`, `app`, `window`, `thread`, `bot` (max 32 per input).
 */
sealed interface ComposerContextWireRecord {
    val mentionId: String

    data class Tab(
        override val mentionId: String,
        val tabId: String,
        val title: String? = null,
        val url: String? = null,
        val environmentId: String? = null,
        val browserInstanceId: String? = null,
    ) : ComposerContextWireRecord

    data class App(
        override val mentionId: String,
        val appBundleId: String,
        val name: String? = null,
    ) : ComposerContextWireRecord

    data class Window(
        override val mentionId: String,
        val appBundleId: String,
        val windowId: String,
        val appName: String? = null,
        val windowTitle: String? = null,
    ) : ComposerContextWireRecord

    data class Thread(
        override val mentionId: String,
        val threadId: String,
        val title: String? = null,
        val machine: ComposerMachineRef? = null,
        /** The bot whose own chat this thread is, when it was picked as a bot. */
        val botId: String? = null,
        val botName: String? = null,
    ) : ComposerContextWireRecord

    data class Bot(
        override val mentionId: String,
        val botId: String,
        val name: String? = null,
    ) : ComposerContextWireRecord
}

/**
 * Coroutine-scoped carrier propagating tracked [ComposerContextWireRecord] items across
 * `GoatCoreClient.sendMessageWithOptions` and `ThreadExtendedActionsClient.createSideChat`
 * without reflection or breaking unowned client interfaces.
 */
class ComposerContextWireContext(
    val records: List<ComposerContextWireRecord>,
) : AbstractCoroutineContextElement(Key) {
    companion object Key : CoroutineContext.Key<ComposerContextWireContext>
}

data class PreparedComposerWirePayload(
    val text: String,
    val contextRecords: List<ComposerContextWireRecord>,
)
