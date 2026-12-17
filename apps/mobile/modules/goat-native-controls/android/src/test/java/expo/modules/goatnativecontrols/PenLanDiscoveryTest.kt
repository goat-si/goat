package expo.modules.goatnativecontrols

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.net.InetAddress

// PenLanDiscovery stays in goat-pen (internal to this module): its helpers are tested here, beside it, while the
// InboundBatcher tests moved with the batcher to goat-native-controls.
class PenLanDiscoveryTest {
  @Test fun discoveryHelpers() {
    val node = "abcdefghijklmnopqrstuvwxyz"
    assertEquals(node, PenLanDiscovery.directNode(node, mapOf("node" to node, "caps" to "direct,relay")))
    assertNull(PenLanDiscovery.directNode(node, mapOf("node" to node, "caps" to "relay")))
    assertNull(PenLanDiscovery.directNode(node, mapOf("node" to "other", "caps" to "direct")))
    assertEquals("192.168.1.20:47021", PenLanDiscovery.hostPort(InetAddress.getByName("192.168.1.20"), 47021))
    assertEquals("[fd7a:115c:a1e0:0:0:0:0:1]:47022", PenLanDiscovery.hostPort(InetAddress.getByName("fd7a:115c:a1e0::1"), 47022))
    assertNull(PenLanDiscovery.hostPort(InetAddress.getByName("192.168.1.20"), 0))
    assertNull(PenLanDiscovery.hostPort(null, 1))
  }
}
