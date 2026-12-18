package expo.modules.goatnativecontrols

import java.net.NetworkInterface

/**
 * Whether an interface of this device holds a Tailscale address: the native form of the Go phone client's
 * LocalTailnet (deleted in mobile Pen L3-B), for the direct-versus-relay re-race. False is a hint, not proof: a VPN may hide its addresses.
 */
object PenTailnet {
  private val TAILNET_V6_PREFIX = byteArrayOf(0xfd.toByte(), 0x7a, 0x11, 0x5c, 0xa1.toByte(), 0xe0.toByte())

  /** 100.64.0.0/10 or fd7a:115c:a1e0::/48; an IPv4-mapped IPv6 address is read as its IPv4 address, as Go's Unmap does. */
  @JvmStatic fun isTailnetAddress(bytes: ByteArray): Boolean {
    var address = bytes
    if (address.size == 16 && (0 until 10).all { address[it] == 0.toByte() } && address[10] == 0xff.toByte() && address[11] == 0xff.toByte()) {
      address = address.copyOfRange(12, 16)
    }
    return when (address.size) {
      4 -> (address[0].toInt() and 0xff) == 100 && (address[1].toInt() and 0xc0) == 0x40
      16 -> TAILNET_V6_PREFIX.indices.all { address[it] == TAILNET_V6_PREFIX[it] }
      else -> false
    }
  }

  @JvmStatic fun localTailnet(): Boolean = runCatching {
    val interfaces = NetworkInterface.getNetworkInterfaces() ?: return@runCatching false
    interfaces.asSequence().flatMap { it.inetAddresses.asSequence() }.any { isTailnetAddress(it.address) }
  }.getOrDefault(false)
}
