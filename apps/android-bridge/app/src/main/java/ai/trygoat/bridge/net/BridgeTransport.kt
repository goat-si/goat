package ai.trygoat.bridge.net

import ai.trygoat.bridge.pairing.PairingLink

enum class LinkEnd {
    LOST,

    /** The host answered 401: the pairing is not valid any more. */
    REFUSED,

    /** The other side could not prove that it knows the pairing token. */
    NOT_VERIFIED,
}

/**
 * A stream to the host that carries one JSON object per message. The phone always opens it. [WebSocketBridgeTransport] dials the
 * address in the pairing code. A Pen 2 adapter implements the same interface: it opens the service
 * [ai.trygoat.bridge.rpc.BridgeProtocol.PEN_SERVICE] and speaks the same WebSocket on
 * [ai.trygoat.bridge.rpc.BridgeProtocol.PATH].
 */
interface BridgeTransport {
    fun open(pairing: PairingLink, deviceId: String, listener: Listener): Link

    interface Link {
        /** False when the message was not taken because the link is closing or too far behind. */
        fun send(text: String): Boolean

        /** Sends what is still waiting and closes. */
        fun close()
    }

    /** Calls come one at a time. Nothing arrives before [onOpen], and [onOpen] only comes after the host proved itself. */
    interface Listener {
        fun onOpen(link: Link)
        fun onText(text: String)
        fun onEnd(end: LinkEnd)
    }
}

