package si.goat.mobile.features.settings

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.remember
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel

/**
 * Thread-safe, token-matched slot for UI-bound dependencies (biometric authorizer, clipboard,
 * navigation/export callbacks) consumed by retained ViewModels across configuration changes.
 *
 * Rebinding on every active composition ensures recreated Activities/screens immediately replace
 * stale closures, and token-matched [unbind] in `DisposableEffect.onDispose` prevents Activity
 * leaks when the screen leaves composition without clobbering a newer composition's binding.
 */
class M4CCallbackSlot<T : Any> {
    private val lock = Any()
    private var current: T? = null
    private var token: Any? = null

    fun bind(value: T): Any = synchronized(lock) {
        val nextToken = Any()
        current = value
        token = nextToken
        nextToken
    }

    fun unbind(expectedToken: Any) {
        synchronized(lock) {
            if (token === expectedToken) {
                current = null
                token = null
            }
        }
    }

    fun clear() {
        synchronized(lock) {
            current = null
            token = null
        }
    }

    fun get(): T? = synchronized(lock) { current }
}

/**
 * Retained AndroidX [ViewModel] holder preserving M4-C feature ViewModels, their
 * [CoroutineScope], and their rebound [M4CCallbackSlot]s across configuration changes
 * (rotation, theme changes, foldable resizes), cancelling all work in [onCleared].
 */
class M4CViewModelHolder : ViewModel() {
    private val lock = Any()
    private var cachedServiceKey: Any? = null
    private var cachedScope: CoroutineScope? = null
    private var cachedInstance: Any? = null
    private val callbackSlots = mutableMapOf<String, M4CCallbackSlot<*>>()

    @Suppress("UNCHECKED_CAST")
    fun <T : Any> slot(name: String): M4CCallbackSlot<T> = synchronized(lock) {
        callbackSlots.getOrPut(name) { M4CCallbackSlot<T>() } as M4CCallbackSlot<T>
    }

    @Suppress("UNCHECKED_CAST")
    fun <T : Any> getOrCreate(
        serviceKey: Any,
        factory: (CoroutineScope) -> T,
    ): T = synchronized(lock) {
        if (cachedServiceKey === serviceKey && cachedInstance != null) {
            return@synchronized cachedInstance as T
        }
        cachedScope?.cancel()
        val nextScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val nextInstance = factory(nextScope)
        cachedServiceKey = serviceKey
        cachedScope = nextScope
        cachedInstance = nextInstance
        nextInstance
    }

    override fun onCleared() {
        synchronized(lock) {
            cachedScope?.cancel()
            cachedScope = null
            cachedServiceKey = null
            cachedInstance = null
            callbackSlots.values.forEach { it.clear() }
            callbackSlots.clear()
        }
        super.onCleared()
    }
}

internal data class M4CRetainedHandle<T : Any>(
    val viewModel: T,
    val holder: M4CViewModelHolder?,
)

/**
 * Remembers an M4-C feature ViewModel retained in the nearest [LocalViewModelStoreOwner] so
 * UI state, pending confirmations, search queries, and in-flight jobs survive configuration
 * changes. Falls back safely to composition-scoped [remember] when rendered without a
 * [androidx.lifecycle.ViewModelStoreOwner] (e.g., isolated preview/test hosts).
 */
@Composable
internal fun <T : Any> rememberM4CRetainedViewModel(
    storeKey: String,
    serviceKey: Any,
    factory: (CoroutineScope, M4CViewModelHolder) -> T,
): M4CRetainedHandle<T> {
    val owner = LocalViewModelStoreOwner.current
    if (owner != null) {
        val holder = remember(owner, storeKey) {
            ViewModelProvider(owner)[storeKey, M4CViewModelHolder::class.java]
        }
        val viewModel = remember(holder, serviceKey) {
            holder.getOrCreate(serviceKey) { scope -> factory(scope, holder) }
        }
        return M4CRetainedHandle(viewModel = viewModel, holder = holder)
    }

    val fallbackHolder = remember(serviceKey) { M4CViewModelHolder() }
    val fallbackScope = remember(serviceKey) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(fallbackScope, fallbackHolder) {
        onDispose {
            fallbackScope.cancel()
        }
    }
    val viewModel = remember(serviceKey, fallbackScope, fallbackHolder) {
        factory(fallbackScope, fallbackHolder)
    }
    return M4CRetainedHandle(viewModel = viewModel, holder = fallbackHolder)
}

/**
 * Convenience overload when the feature ViewModel needs no retained UI callback slots.
 */
@Composable
internal fun <T : Any> rememberM4CRetainedViewModel(
    storeKey: String,
    serviceKey: Any,
    factory: (CoroutineScope) -> T,
): T = rememberM4CRetainedViewModel(
    storeKey = storeKey,
    serviceKey = serviceKey,
    factory = { scope, _ -> factory(scope) },
).viewModel

/**
 * Binds [value] into the named [M4CCallbackSlot] on [holder] for the lifetime of the current
 * composition, automatically unbinding on disposal with token matching so recreation cleanly
 * swaps to the new screen's dependency without leaking the prior Activity.
 */
@Composable
internal fun <T : Any> BindM4CCallbackSlot(
    holder: M4CViewModelHolder?,
    slotName: String,
    value: T?,
) {
    if (holder == null) return
    val slot = remember(holder, slotName) { holder.slot<T>(slotName) }
    DisposableEffect(slot, value) {
        val token = value?.let { slot.bind(it) }
        onDispose {
            if (token != null) {
                slot.unbind(token)
            }
        }
    }
}
