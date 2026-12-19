import CoreGraphics
import Foundation

/// SVG path data (the `d` attribute) into a CGPath: M L H V C S Q T A Z, absolute and relative, with
/// implicit repeats. Returns nil for anything it cannot read, so the roster can fall back instead of
/// drawing half a face.
enum RosterSvgPath {
  static func parse(_ data: String) -> CGPath? {
    var scanner = Scanner(data)
    let path = CGMutablePath()
    var current = CGPoint.zero
    var start = CGPoint.zero
    var lastControl: CGPoint?
    var lastCommand: Character = " "
    var command: Character?
    while true {
      scanner.skipSeparators()
      if scanner.atEnd { break }
      if let letter = scanner.readCommand() {
        command = letter
      } else if command == nil {
        return nil
      } else if command == "M" {
        command = "L"
      } else if command == "m" {
        command = "l"
      }
      guard let cmd = command else { return nil }
      let relative = cmd.isLowercase
      let base = relative ? current : .zero
      func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: base.x + x, y: base.y + y) }
      switch cmd.uppercased().first! {
      case "M":
        guard let x = scanner.number(), let y = scanner.number() else { return nil }
        current = point(x, y)
        start = current
        path.move(to: current)
        lastControl = nil
      case "L":
        guard let x = scanner.number(), let y = scanner.number(), !path.isEmpty else { return nil }
        current = point(x, y)
        path.addLine(to: current)
        lastControl = nil
      case "H":
        guard let x = scanner.number(), !path.isEmpty else { return nil }
        current = CGPoint(x: relative ? current.x + x : x, y: current.y)
        path.addLine(to: current)
        lastControl = nil
      case "V":
        guard let y = scanner.number(), !path.isEmpty else { return nil }
        current = CGPoint(x: current.x, y: relative ? current.y + y : y)
        path.addLine(to: current)
        lastControl = nil
      case "C":
        guard let x1 = scanner.number(), let y1 = scanner.number(), let x2 = scanner.number(),
              let y2 = scanner.number(), let x = scanner.number(), let y = scanner.number(), !path.isEmpty
        else { return nil }
        let c2 = point(x2, y2)
        current = point(x, y)
        path.addCurve(to: current, control1: point(x1, y1), control2: c2)
        lastControl = c2
      case "S":
        guard let x2 = scanner.number(), let y2 = scanner.number(), let x = scanner.number(),
              let y = scanner.number(), !path.isEmpty
        else { return nil }
        let c1 = "CcSs".contains(lastCommand) ? reflect(lastControl, about: current) : current
        let c2 = point(x2, y2)
        current = point(x, y)
        path.addCurve(to: current, control1: c1, control2: c2)
        lastControl = c2
      case "Q":
        guard let x1 = scanner.number(), let y1 = scanner.number(), let x = scanner.number(),
              let y = scanner.number(), !path.isEmpty
        else { return nil }
        let control = point(x1, y1)
        current = point(x, y)
        path.addQuadCurve(to: current, control: control)
        lastControl = control
      case "T":
        guard let x = scanner.number(), let y = scanner.number(), !path.isEmpty else { return nil }
        let control = "QqTt".contains(lastCommand) ? reflect(lastControl, about: current) : current
        current = point(x, y)
        path.addQuadCurve(to: current, control: control)
        lastControl = control
      case "A":
        guard let rx = scanner.number(), let ry = scanner.number(), let rotation = scanner.number(),
              let large = scanner.flag(), let sweep = scanner.flag(), let x = scanner.number(),
              let y = scanner.number(), !path.isEmpty
        else { return nil }
        let end = point(x, y)
        addArc(path, from: current, to: end, rx: rx, ry: ry, rotation: rotation, large: large, sweep: sweep)
        current = end
        lastControl = nil
      case "Z":
        path.closeSubpath()
        current = start
        lastControl = nil
      default:
        return nil
      }
      lastCommand = cmd
      if cmd == "Z" || cmd == "z" { command = nil }
    }
    return path.isEmpty ? nil : path.copy()
  }

  private static func reflect(_ control: CGPoint?, about point: CGPoint) -> CGPoint {
    guard let control else { return point }
    return CGPoint(x: 2 * point.x - control.x, y: 2 * point.y - control.y)
  }

  /// SVG arc (endpoint form, SVG 1.1 F.6.5) as cubic Béziers of at most 90 degrees each.
  static func addArc(
    _ path: CGMutablePath, from p0: CGPoint, to p1: CGPoint, rx rxIn: CGFloat, ry ryIn: CGFloat,
    rotation: CGFloat, large: Bool, sweep: Bool
  ) {
    var rx = abs(rxIn)
    var ry = abs(ryIn)
    if p0 == p1 { return }
    if rx == 0 || ry == 0 {
      path.addLine(to: p1)
      return
    }
    let phi = rotation * .pi / 180
    let cosPhi = cos(phi)
    let sinPhi = sin(phi)
    let dx = (p0.x - p1.x) / 2
    let dy = (p0.y - p1.y) / 2
    let x1p = cosPhi * dx + sinPhi * dy
    let y1p = -sinPhi * dx + cosPhi * dy
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry)
    if lambda > 1 {
      rx *= sqrt(lambda)
      ry *= sqrt(lambda)
    }
    let numerator = rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p
    let denominator = rx * rx * y1p * y1p + ry * ry * x1p * x1p
    var factor = denominator == 0 ? 0 : sqrt(max(0, numerator / denominator))
    if large == sweep { factor = -factor }
    let cxp = factor * rx * y1p / ry
    let cyp = -factor * ry * x1p / rx
    let cx = cosPhi * cxp - sinPhi * cyp + (p0.x + p1.x) / 2
    let cy = sinPhi * cxp + cosPhi * cyp + (p0.y + p1.y) / 2
    func angle(_ ux: CGFloat, _ uy: CGFloat, _ vx: CGFloat, _ vy: CGFloat) -> CGFloat {
      let a = atan2(ux * vy - uy * vx, ux * vx + uy * vy)
      return a
    }
    let theta1 = angle(1, 0, (x1p - cxp) / rx, (y1p - cyp) / ry)
    var delta = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry)
    if !sweep && delta > 0 { delta -= 2 * .pi }
    if sweep && delta < 0 { delta += 2 * .pi }
    let segments = max(1, Int(ceil(abs(delta) / (.pi / 2) - 0.001)))
    let step = delta / CGFloat(segments)
    let k = 4.0 / 3.0 * tan(step / 4)
    var theta = theta1
    for _ in 0..<segments {
      let cos1 = cos(theta)
      let sin1 = sin(theta)
      let cos2 = cos(theta + step)
      let sin2 = sin(theta + step)
      func map(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
        CGPoint(x: cx + rx * x * cosPhi - ry * y * sinPhi, y: cy + rx * x * sinPhi + ry * y * cosPhi)
      }
      let c1 = map(cos1 - k * sin1, sin1 + k * cos1)
      let c2 = map(cos2 + k * sin2, sin2 - k * cos2)
      let end = map(cos2, sin2)
      path.addCurve(to: end, control1: c1, control2: c2)
      theta += step
    }
  }

  private struct Scanner {
    let chars: [Character]
    var index = 0
    init(_ text: String) { chars = Array(text) }
    var atEnd: Bool { index >= chars.count }

    mutating func skipSeparators() {
      while index < chars.count, chars[index] == " " || chars[index] == "," || chars[index] == "\n"
        || chars[index] == "\t" || chars[index] == "\r"
      {
        index += 1
      }
    }

    mutating func readCommand() -> Character? {
      guard index < chars.count, "MmLlHhVvCcSsQqTtAaZz".contains(chars[index]) else { return nil }
      defer { index += 1 }
      return chars[index]
    }

    mutating func flag() -> Bool? {
      skipSeparators()
      guard index < chars.count, chars[index] == "0" || chars[index] == "1" else { return nil }
      defer { index += 1 }
      return chars[index] == "1"
    }

    mutating func number() -> CGFloat? {
      skipSeparators()
      var text = ""
      var seenDot = false
      var seenExponent = false
      if index < chars.count, chars[index] == "-" || chars[index] == "+" {
        text.append(chars[index])
        index += 1
      }
      while index < chars.count {
        let c = chars[index]
        if c.isASCII, c.isNumber {
          text.append(c)
        } else if c == ".", !seenDot, !seenExponent {
          seenDot = true
          text.append(c)
        } else if (c == "e" || c == "E"), !seenExponent, !text.isEmpty {
          seenExponent = true
          text.append(c)
          if index + 1 < chars.count, chars[index + 1] == "-" || chars[index + 1] == "+" {
            index += 1
            text.append(chars[index])
          }
        } else {
          break
        }
        index += 1
      }
      guard let value = Double(text), value.isFinite else { return nil }
      return CGFloat(value)
    }
  }
}
