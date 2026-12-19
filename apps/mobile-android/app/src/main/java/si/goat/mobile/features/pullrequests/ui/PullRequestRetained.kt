package si.goat.mobile.features.pullrequests.ui

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel

/**
 * State holders of one stack entry, kept in that entry's ViewModelStore (GoatNavigationHost gives each entry its
 * own, cleared when the entry leaves the stack). They survive activity recreation and being covered by another
 * card, as RN keeps a mounted screen's state (React Navigation keeps covered screens mounted).
 */
class PullRequestRetainedHolders : ViewModel() {
    /** Main-thread scope for holder work; cancelled when the entry leaves the stack. */
    val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val holders = HashMap<String, Any>()

    @Suppress("UNCHECKED_CAST")
    fun <T : Any> getOrPut(key: String, create: (CoroutineScope) -> T): T =
        holders.getOrPut(key) { create(scope) } as T

    override fun onCleared() {
        scope.cancel()
        holders.clear()
    }
}

/**
 * The retained key for a holder named [type]: the identity of the [client] it talks to and every input that would
 * make a different holder. A holder never outlives its client: when the activity is recreated with a new client
 * (the debug demo launch builds one per activity), the screen gets a new holder bound to that client.
 */
fun retainedKey(type: String, client: Any, vararg inputs: Any?): String =
    type + ":" + System.identityHashCode(client) + "|" + inputs.joinToString("|")

/**
 * Returns the holder stored under [key] in the current entry, creating it with the entry's retained scope.
 * The key must name the holder type and every input that would make a different holder.
 */
@Composable
fun <T : Any> rememberRetained(key: String, create: (CoroutineScope) -> T): T {
    val owner = checkNotNull(LocalViewModelStoreOwner.current) { "rememberRetained needs a ViewModelStoreOwner" }
    val holders = remember(owner) { ViewModelProvider(owner)[PullRequestRetainedHolders::class.java] }
    return remember(holders, key) { holders.getOrPut(key, create) }
}
