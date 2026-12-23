package ai.trygoat.bridge.net

import ai.trygoat.bridge.pairing.BridgeProof
import ai.trygoat.bridge.pairing.PairingLink
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** Dials a real local server that checks and gives proofs the way the host does. */
class WebSocketBridgeTransportTest {
    private val token = "a".repeat(40)
    private val server = MockWebServer()
    private val received = LinkedBlockingQueue<String>()
    private var hostToken = token
    private var greeting: String? = null

    private class Recorder : BridgeTransport.Listener {
        val calls = LinkedBlockingQueue<String>()
        var link: BridgeTransport.Link? = null

        override fun onOpen(link: BridgeTransport.Link) {
            this.link = link
            calls += "open"
        }

        override fun onText(text: String) {
            calls += "text $text"
        }

        override fun onEnd(end: LinkEnd) {
            calls += end.name
        }

        fun next(): String? = calls.poll(10, TimeUnit.SECONDS)
    }

    @Before
    fun start() {
        server.dispatcher = object : Dispatcher() {
            override fun dispatch(request: RecordedRequest): MockResponse {
                val device = request.getHeader(BridgeProof.DEVICE_HEADER).orEmpty()
                val nonce = request.getHeader(BridgeProof.NONCE_HEADER).orEmpty()
                val proof = request.getHeader(BridgeProof.PROOF_HEADER)
                if (!BridgeProof.matches(BridgeProof.device(token, device, nonce), proof)) return MockResponse().setResponseCode(401)
                return MockResponse()
                    .withWebSocketUpgrade(object : WebSocketListener() {
                        override fun onOpen(webSocket: WebSocket, response: okhttp3.Response) {
                            greeting?.let(webSocket::send)
                        }

                        override fun onMessage(webSocket: WebSocket, text: String) {
                            received += text
                        }

                        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                            webSocket.close(1000, null)
                        }
                    })
                    .setHeader(BridgeProof.PROOF_HEADER, BridgeProof.host(hostToken, device, nonce))
            }
        }
        server.start()
    }

    @After
    fun stop() = server.shutdown()

    private fun dial(withToken: String = token) = Recorder().also {
        val endpoint = "ws://127.0.0.1:" + server.port + "/android-bridge/v1"
        WebSocketBridgeTransport().open(PairingLink(endpoint, withToken), "device-1", it)
    }

    @Test
    fun aHostThatKnowsTheTokenIsConnected() {
        greeting = "hello"
        val client = dial()
        assertEquals("open", client.next())
        assertEquals("text hello", client.next())
        assertTrue(client.link!!.send("answer"))
        assertEquals("answer", received.poll(10, TimeUnit.SECONDS))
        client.link!!.close()
        assertEquals("LOST", client.next())
    }

    @Test
    fun theTokenIsNeverSentAndEveryDialHasANewNonce() {
        repeat(2) { assertEquals("open", dial().next()) }
        val requests = List(2) { server.takeRequest(10, TimeUnit.SECONDS)!! }
        assertNotEquals(requests[0].getHeader(BridgeProof.NONCE_HEADER), requests[1].getHeader(BridgeProof.NONCE_HEADER))
        for (request in requests) {
            assertEquals("/android-bridge/v1", request.path)
            assertTrue((request.requestLine + request.headers).contains(token).not())
        }
    }

    @Test
    fun aHostWithoutTheTokenGetsNothingDone() {
        hostToken = "b".repeat(40)
        greeting = "observe"
        val client = dial()
        assertEquals("NOT_VERIFIED", client.next())
        assertNull(client.calls.poll(300, TimeUnit.MILLISECONDS))
        assertNull(client.link)
    }

    @Test
    fun a401MeansPairAgain() {
        assertEquals("REFUSED", dial(withToken = "c".repeat(40)).next())
    }
}

