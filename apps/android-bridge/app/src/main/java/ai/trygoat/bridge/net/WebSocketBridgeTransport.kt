package ai.trygoat.bridge.net

import ai.trygoat.bridge.pairing.BridgeProof
import ai.trygoat.bridge.pairing.PairingLink
import ai.trygoat.bridge.rpc.BridgeProtocol
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import java.net.Proxy
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class WebSocketBridgeTransport : BridgeTransport {
    private val client = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(15, TimeUnit.SECONDS)
        // Without an answer to a ping the link counts as lost, also when a network disappears silently.
        .pingInterval(20, TimeUnit.SECONDS)
        // A redirect would hand the proof to another address.
        .followRedirects(false)
        .followSslRedirects(false)
        .retryOnConnectionFailure(false)
        .build()

    override fun open(pairing: PairingLink, deviceId: String, listener: BridgeTransport.Listener): BridgeTransport.Link {
        val nonce = BridgeProof.newNonce()
        val expected = BridgeProof.host(pairing.token, deviceId, nonce)
        val request = Request.Builder()
            .url(pairing.endpoint)
            .header(BridgeProof.DEVICE_HEADER, deviceId)
            .header(BridgeProof.NONCE_HEADER, nonce)
            .header(BridgeProof.PROOF_HEADER, BridgeProof.device(pairing.token, deviceId, nonce))
            .build()
        val dialer = if (pairing.isLoopback) client.newBuilder().proxy(Proxy.NO_PROXY).build() else client
        val events = Events(expected, listener)
        return SocketLink(dialer.newWebSocket(request, events))
    }

    private class SocketLink(private val socket: WebSocket) : BridgeTransport.Link {
        override fun send(text: String): Boolean = socket.send(text)

        override fun close() {
            if (!socket.close(1000, null)) socket.cancel()
        }
    }

    private class Events(private val expectedProof: String, private val listener: BridgeTransport.Listener) : WebSocketListener() {
        private val ended = AtomicBoolean()

        @Volatile
        private var verified = false

        override fun onOpen(webSocket: WebSocket, response: Response) {
            if (!BridgeProof.matches(expectedProof, response.header(BridgeProof.PROOF_HEADER))) {
                end(LinkEnd.NOT_VERIFIED)
                webSocket.cancel()
                return
            }
            verified = true
            listener.onOpen(SocketLink(webSocket))
        }

        override fun onMessage(webSocket: WebSocket, text: String) {
            if (!verified) return
            // The library has the whole message in memory by now. The limit still ends a link that ignores it.
            if (text.length > BridgeProtocol.MAX_FRAME_BYTES) {
                webSocket.cancel()
                end(LinkEnd.LOST)
                return
            }
            listener.onText(text)
        }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
            webSocket.close(1003, null)
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
            webSocket.close(1000, null)
            end(LinkEnd.LOST)
        }

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) = end(LinkEnd.LOST)

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) =
            end(if (response?.code == 401) LinkEnd.REFUSED else LinkEnd.LOST)

        private fun end(end: LinkEnd) {
            if (ended.compareAndSet(false, true)) listener.onEnd(end)
        }
    }
}

