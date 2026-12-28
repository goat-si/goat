package ai.trygoat.bridge.rpc

import ai.trygoat.bridge.net.BridgeLinkSupervisor
import ai.trygoat.bridge.net.BridgeTransport
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.UUID

/** One connection. Operations run in order, while health and control_state are answered at once. */
class BridgeSession(
    parent: CoroutineScope,
    private val link: BridgeTransport.Link,
    private val dispatcher: BridgeRpcDispatcher,
    private val now: () -> Long,
    private val onControlAnswered: () -> Unit,
) : BridgeLinkSupervisor.Session {
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]))
    private val queue = Channel<BridgeRequest>(MAX_WAITING)
    private val id = UUID.randomUUID().toString()

    init {
        scope.launch {
            for (request in queue) link.send(dispatcher.dispatch(request, id))
        }
    }

    override fun onText(text: String) {
        val request = try {
            BridgeWire.parse(text)
        } catch (error: InvalidRequest) {
            link.send(BridgeWire.failure(error.id, error.toBridgeException()))
            return
        } catch (error: BridgeException) {
            link.send(BridgeWire.failure("", error))
            return
        }
        if (request.op in BridgeRpcDispatcher.IMMEDIATE_OPS) {
            scope.launch {
                link.send(dispatcher.dispatch(request, id))
                if (request.op == "control_state") onControlAnswered()
            }
        } else if (!queue.trySend(dispatcher.onArrival(request)).isSuccess) {
            link.send(BridgeWire.failure(request.id, BridgeException(ErrorCode.BUSY, "Too many requests are waiting.")))
        }
    }

    fun sendEvent(name: String, payload: JSONObject): Boolean = link.send(BridgeWire.event(name, now(), payload))

    /** Stops running work. A gesture that Android already has still finishes, which takes three seconds at most. */
    override fun close() {
        queue.close()
        scope.cancel()
        dispatcher.endSession(id)
    }

    private companion object {
        const val MAX_WAITING = 32
    }
}

