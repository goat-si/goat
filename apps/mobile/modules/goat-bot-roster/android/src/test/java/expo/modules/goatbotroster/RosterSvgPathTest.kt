package expo.modules.goatbotroster

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class RosterSvgPathTest {
  private fun box(data: String) = RosterSvgPath.bounds(RosterSvgPath.parse(data)!!)

  @Test
  fun readsAbsoluteRelativeAndImplicitCommands() {
    assertArrayEquals(doubleArrayOf(0.0, 0.0, 10.0, 10.0), box("M0 0 H10 V10 H0 Z"), 1e-9)
    assertArrayEquals(doubleArrayOf(2.0, 2.0, 6.0, 6.0), box("m2 2 l4 0 l0 4 l-4 0 z"), 1e-9)
    assertArrayEquals(doubleArrayOf(0.0, 0.0, 10.0, 10.0), box("M0 0 10 0 10 10"), 1e-9)
    assertArrayEquals(doubleArrayOf(1.5, -2.5, 3.0, 4.0), box("M1.5-2.5L3,4e0"), 1e-9)
  }

  @Test
  fun turnsArcsIntoCurvesThatEndWhereTheArcEnds() {
    val circle = RosterSvgPath.parse("M0 5 a5 5 0 0 1 10 0 a5 5 0 0 1 -10 0 z")!!
    val ends = circle.filterIsInstance<RosterPathOp.Cubic>()
    assertEquals(4, ends.size)
    assertEquals(10.0, ends[1].x, 1e-9)
    assertEquals(0.0, ends.last().x, 1e-9)
    // Flags packed without separators, as SVG allows.
    val half = RosterSvgPath.parse("M0 0A5 5 0 1110 0")!!.filterIsInstance<RosterPathOp.Cubic>()
    assertEquals(10.0, half.last().x, 1e-9)
    assertEquals(2, half.size)
  }

  @Test
  fun readsCurvesAndTheirShorthands() {
    assertNotNull(RosterSvgPath.parse("M0 0 Q 5 10 10 0 T 20 0"))
    assertNotNull(RosterSvgPath.parse("M0 0 C 0 10 10 10 10 0 S 20 -10 20 0"))
    assertNotNull(RosterSvgPath.parse("M14 4l6 6-2 2-3-1-4 4 1 3-2 2-3.5-3.5L3 20l3.5-3.5L3 13l2-2 3 1 4-4-1-3 2-2z"))
  }

  @Test
  fun refusesWhatItCannotRead() {
    assertNull(RosterSvgPath.parse(""))
    assertNull(RosterSvgPath.parse("L0 0"))
    assertNull(RosterSvgPath.parse("M0 0 X 5"))
    assertNull(RosterSvgPath.parse("M0 0 L5"))
    assertNull(RosterSvgPath.parse("M0 0 A 5 5 0 2 0 10 0"))
  }

  @Test
  fun readsTheColoursThemeColorToNativeColorWrites() {
    assertEquals(0xFFFF0000.toInt(), RosterColor.parse("#FF0000"))
    assertEquals(0x80FF0000.toInt(), RosterColor.parse("#ff000080"))
    assertEquals(0x800A141E.toInt(), RosterColor.parse("rgba(10, 20, 30, 0.5)"))
    assertNull(RosterColor.parse("oklch(0.5 0.1 200)"))
    assertNull(RosterColor.parse("rgba(300, 0, 0, 1)"))
    assertNull(RosterColor.parse("rgba(0, 0, 0, 2)"))
  }
}
