package si.goat.mobile.features.bots.tab

import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin
import kotlin.math.sqrt
import kotlin.math.tan

/** One drawing step of a parsed path, in absolute coordinates (pure, so it is tested on the JVM). */
sealed interface RosterPathOp {
  data class Move(val x: Double, val y: Double) : RosterPathOp
  data class Line(val x: Double, val y: Double) : RosterPathOp
  data class Cubic(val x1: Double, val y1: Double, val x2: Double, val y2: Double, val x: Double, val y: Double) : RosterPathOp
  data class Quad(val x1: Double, val y1: Double, val x: Double, val y: Double) : RosterPathOp
  data object Close : RosterPathOp
}

/**
 * SVG path data (the `d` attribute) into drawing steps: M L H V C S Q T A Z, absolute and relative, with
 * implicit repeats; arcs become cubic Béziers. Null for anything it cannot read, so the roster falls back
 * instead of drawing half a face. Same rules as ios/RosterSvgPath.swift.
 */
object RosterSvgPath {
  fun parse(data: String): List<RosterPathOp>? {
    val scanner = Scanner(data)
    val ops = ArrayList<RosterPathOp>()
    var cx = 0.0
    var cy = 0.0
    var sx = 0.0
    var sy = 0.0
    var lastControl: Pair<Double, Double>? = null
    var lastCommand = ' '
    var command: Char? = null
    while (true) {
      scanner.skipSeparators()
      if (scanner.atEnd) break
      val letter = scanner.readCommand()
      if (letter != null) {
        command = letter
      } else if (command == null) {
        return null
      } else if (command == 'M') {
        command = 'L'
      } else if (command == 'm') {
        command = 'l'
      }
      val cmd = command ?: return null
      val relative = cmd.isLowerCase()
      val bx = if (relative) cx else 0.0
      val by = if (relative) cy else 0.0
      when (cmd.uppercaseChar()) {
        'M' -> {
          val x = scanner.number() ?: return null
          val y = scanner.number() ?: return null
          cx = bx + x; cy = by + y; sx = cx; sy = cy
          ops.add(RosterPathOp.Move(cx, cy))
          lastControl = null
        }
        'L' -> {
          val x = scanner.number() ?: return null
          val y = scanner.number() ?: return null
          if (ops.isEmpty()) return null
          cx = bx + x; cy = by + y
          ops.add(RosterPathOp.Line(cx, cy))
          lastControl = null
        }
        'H' -> {
          val x = scanner.number() ?: return null
          if (ops.isEmpty()) return null
          cx = if (relative) cx + x else x
          ops.add(RosterPathOp.Line(cx, cy))
          lastControl = null
        }
        'V' -> {
          val y = scanner.number() ?: return null
          if (ops.isEmpty()) return null
          cy = if (relative) cy + y else y
          ops.add(RosterPathOp.Line(cx, cy))
          lastControl = null
        }
        'C' -> {
          val v = scanner.numbers(6) ?: return null
          if (ops.isEmpty()) return null
          val c2x = bx + v[2]; val c2y = by + v[3]
          cx = bx + v[4]; cy = by + v[5]
          ops.add(RosterPathOp.Cubic(bx + v[0], by + v[1], c2x, c2y, cx, cy))
          lastControl = c2x to c2y
        }
        'S' -> {
          val v = scanner.numbers(4) ?: return null
          if (ops.isEmpty()) return null
          val c1 = if (lastCommand in "CcSs") reflect(lastControl, cx, cy) else cx to cy
          val c2x = bx + v[0]; val c2y = by + v[1]
          cx = bx + v[2]; cy = by + v[3]
          ops.add(RosterPathOp.Cubic(c1.first, c1.second, c2x, c2y, cx, cy))
          lastControl = c2x to c2y
        }
        'Q' -> {
          val v = scanner.numbers(4) ?: return null
          if (ops.isEmpty()) return null
          val qx = bx + v[0]; val qy = by + v[1]
          cx = bx + v[2]; cy = by + v[3]
          ops.add(RosterPathOp.Quad(qx, qy, cx, cy))
          lastControl = qx to qy
        }
        'T' -> {
          val x = scanner.number() ?: return null
          val y = scanner.number() ?: return null
          if (ops.isEmpty()) return null
          val q = if (lastCommand in "QqTt") reflect(lastControl, cx, cy) else cx to cy
          cx = bx + x; cy = by + y
          ops.add(RosterPathOp.Quad(q.first, q.second, cx, cy))
          lastControl = q
        }
        'A' -> {
          val rx = scanner.number() ?: return null
          val ry = scanner.number() ?: return null
          val rotation = scanner.number() ?: return null
          val large = scanner.flag() ?: return null
          val sweep = scanner.flag() ?: return null
          val x = scanner.number() ?: return null
          val y = scanner.number() ?: return null
          if (ops.isEmpty()) return null
          val ex = bx + x
          val ey = by + y
          arc(ops, cx, cy, ex, ey, rx, ry, rotation, large, sweep)
          cx = ex; cy = ey
          lastControl = null
        }
        'Z' -> {
          ops.add(RosterPathOp.Close)
          cx = sx; cy = sy
          lastControl = null
        }
        else -> return null
      }
      lastCommand = cmd
      if (cmd == 'Z' || cmd == 'z') command = null
    }
    return ops.ifEmpty { null }
  }

  private fun reflect(control: Pair<Double, Double>?, x: Double, y: Double): Pair<Double, Double> =
    if (control == null) x to y else (2 * x - control.first) to (2 * y - control.second)

  /** SVG arc (endpoint form, SVG 1.1 F.6.5) as cubic Béziers of at most 90 degrees each. */
  fun arc(
    ops: MutableList<RosterPathOp>, x0: Double, y0: Double, x1: Double, y1: Double,
    rxIn: Double, ryIn: Double, rotation: Double, large: Boolean, sweep: Boolean,
  ) {
    var rx = abs(rxIn)
    var ry = abs(ryIn)
    if (x0 == x1 && y0 == y1) return
    if (rx == 0.0 || ry == 0.0) {
      ops.add(RosterPathOp.Line(x1, y1))
      return
    }
    val phi = Math.toRadians(rotation)
    val cosPhi = cos(phi)
    val sinPhi = sin(phi)
    val dx = (x0 - x1) / 2
    val dy = (y0 - y1) / 2
    val x1p = cosPhi * dx + sinPhi * dy
    val y1p = -sinPhi * dx + cosPhi * dy
    val lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry)
    if (lambda > 1) {
      rx *= sqrt(lambda)
      ry *= sqrt(lambda)
    }
    val numerator = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p
    val denominator = rx * rx * y1p * y1p + ry * ry * x1p * x1p
    var factor = if (denominator == 0.0) 0.0 else sqrt(max(0.0, numerator / denominator))
    if (large == sweep) factor = -factor
    val cxp = factor * rx * y1p / ry
    val cyp = -factor * ry * x1p / rx
    val cx = cosPhi * cxp - sinPhi * cyp + (x0 + x1) / 2
    val cy = sinPhi * cxp + cosPhi * cyp + (y0 + y1) / 2
    fun angle(ux: Double, uy: Double, vx: Double, vy: Double) = atan2(ux * vy - uy * vx, ux * vx + uy * vy)
    val theta1 = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry)
    var delta = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry)
    if (!sweep && delta > 0) delta -= 2 * Math.PI
    if (sweep && delta < 0) delta += 2 * Math.PI
    val segments = max(1, ceil(abs(delta) / (Math.PI / 2) - 0.001).toInt())
    val step = delta / segments
    val k = 4.0 / 3.0 * tan(step / 4)
    var theta = theta1
    fun mapX(x: Double, y: Double) = cx + rx * x * cosPhi - ry * y * sinPhi
    fun mapY(x: Double, y: Double) = cy + rx * x * sinPhi + ry * y * cosPhi
    repeat(segments) {
      val cos1 = cos(theta)
      val sin1 = sin(theta)
      val cos2 = cos(theta + step)
      val sin2 = sin(theta + step)
      ops.add(
        RosterPathOp.Cubic(
          mapX(cos1 - k * sin1, sin1 + k * cos1), mapY(cos1 - k * sin1, sin1 + k * cos1),
          mapX(cos2 + k * sin2, sin2 - k * cos2), mapY(cos2 + k * sin2, sin2 - k * cos2),
          mapX(cos2, sin2), mapY(cos2, sin2),
        ),
      )
      theta += step
    }
  }

  /** The points a path passes through and its control points, for bounds in tests. */
  fun bounds(ops: List<RosterPathOp>): DoubleArray {
    var minX = Double.MAX_VALUE; var minY = Double.MAX_VALUE
    var maxX = -Double.MAX_VALUE; var maxY = -Double.MAX_VALUE
    fun add(x: Double, y: Double) {
      minX = minOf(minX, x); minY = minOf(minY, y); maxX = maxOf(maxX, x); maxY = maxOf(maxY, y)
    }
    for (op in ops) when (op) {
      is RosterPathOp.Move -> add(op.x, op.y)
      is RosterPathOp.Line -> add(op.x, op.y)
      is RosterPathOp.Cubic -> { add(op.x, op.y) }
      is RosterPathOp.Quad -> { add(op.x, op.y) }
      RosterPathOp.Close -> Unit
    }
    return doubleArrayOf(minX, minY, maxX, maxY)
  }

  private class Scanner(text: String) {
    private val chars = text.toCharArray()
    private var index = 0
    val atEnd get() = index >= chars.size

    fun skipSeparators() {
      while (index < chars.size && (chars[index] == ' ' || chars[index] == ',' || chars[index] == '\n' ||
          chars[index] == '\t' || chars[index] == '\r')) index++
    }

    fun readCommand(): Char? {
      if (index >= chars.size || chars[index] !in "MmLlHhVvCcSsQqTtAaZz") return null
      return chars[index++]
    }

    fun numbers(count: Int): DoubleArray? {
      val out = DoubleArray(count)
      for (i in 0 until count) out[i] = number() ?: return null
      return out
    }

    fun flag(): Boolean? {
      skipSeparators()
      if (index >= chars.size || (chars[index] != '0' && chars[index] != '1')) return null
      return chars[index++] == '1'
    }

    fun number(): Double? {
      skipSeparators()
      val text = StringBuilder()
      var seenDot = false
      var seenExponent = false
      if (index < chars.size && (chars[index] == '-' || chars[index] == '+')) text.append(chars[index++])
      while (index < chars.size) {
        val c = chars[index]
        if (c in '0'..'9') {
          text.append(c)
        } else if (c == '.' && !seenDot && !seenExponent) {
          seenDot = true
          text.append(c)
        } else if ((c == 'e' || c == 'E') && !seenExponent && text.isNotEmpty()) {
          seenExponent = true
          text.append(c)
          if (index + 1 < chars.size && (chars[index + 1] == '-' || chars[index + 1] == '+')) text.append(chars[++index])
        } else {
          break
        }
        index++
      }
      val value = text.toString().toDoubleOrNull() ?: return null
      return if (value.isFinite()) value else null
    }
  }
}
