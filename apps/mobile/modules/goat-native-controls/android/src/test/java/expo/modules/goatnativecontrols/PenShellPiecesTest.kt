package expo.modules.goatnativecontrols

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** The Go-free shell's pure pieces (mobile Pen L1-E); the iOS twins run in tests/swift/main.swift. */
class PenShellPiecesTest {
  @Test fun goUseRecordsEntriesInOrderAndTransportUse() {
    val use = PenGoUse()
    assertFalse(use.transportUsed)
    use.note("relayList", transport = false)
    use.note("directAddrOwner", transport = false)
    assertFalse(use.transportUsed)
    use.note("dial", transport = true)
    use.note("dial", transport = true)
    assertTrue(use.transportUsed)
    assertEquals(listOf("relayList", "directAddrOwner", "dial x2"), use.entries)
  }

  @Test fun tailnetMatchesGoIsTailnetAddr() {
    fun bytes(vararg values: Int) = ByteArray(values.size) { values[it].toByte() }
    assertTrue(PenTailnet.isTailnetAddress(bytes(100, 64, 0, 1)))
    assertTrue(PenTailnet.isTailnetAddress(bytes(100, 127, 255, 254)))
    assertFalse(PenTailnet.isTailnetAddress(bytes(100, 63, 255, 255)))
    assertFalse(PenTailnet.isTailnetAddress(bytes(100, 128, 0, 0)))
    assertFalse(PenTailnet.isTailnetAddress(bytes(192, 168, 1, 2)))
    assertTrue(PenTailnet.isTailnetAddress(bytes(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 100, 100, 1, 2)))
    val tailnet6 = bytes(0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0, 0xab, 0xcd, 0, 0, 0, 0, 0, 0, 0, 1)
    assertTrue(PenTailnet.isTailnetAddress(tailnet6))
    assertFalse(PenTailnet.isTailnetAddress(tailnet6.copyOf().also { it[5] = 0xe1.toByte() }))
    assertFalse(PenTailnet.isTailnetAddress(bytes(1, 2, 3)))
  }

  @Test fun listenersFanOutAndRemoveOnlyTheirOwn() {
    val fan = PenShellListeners<String>()
    val first = mutableListOf<String>()
    val second = mutableListOf<String>()
    val firstToken = fan.add { first.add(it) }
    val secondToken = fan.add { second.add(it) }
    fan.emit("a")
    fan.remove(firstToken)
    fan.emit("b")
    assertEquals(listOf("a"), first)
    assertEquals(listOf("a", "b"), second)
    var removedInside = false
    val selfRemoving = fan.add { removedInside = true }
    fan.add { fan.remove(selfRemoving) }
    fan.emit("c")
    assertTrue(removedInside)
    assertEquals(2, fan.count)
    fan.remove(secondToken)
  }
}
