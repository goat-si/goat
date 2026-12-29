import Foundation
import SwiftUI

// MARK: - Rendering Mode

/// Controls whether a provider or channel glyph renders in monochrome template ink (`PHIL-03`)
/// or using official vendor colors.
public enum GoatGlyphRenderingMode: String, Sendable, Equatable, Hashable {
    /// Monochrome ink inheriting SwiftUI `.foregroundStyle(...)` (default across chrome and pickers).
    case monochrome
    /// Official vendor colors for chromatic marks; monochrome brands adapt automatically to Light/Dark ink.
    case brand
}

// MARK: - Pure SwiftUI SVG Path Parser

/// Pre-parsed, immutable vector path operation in source SVG `viewBox` coordinates.
public enum GoatSVGPathCommand: Sendable, Equatable {
    case move(CGPoint)
    case line(CGPoint)
    case quad(to: CGPoint, control: CGPoint)
    case cubic(to: CGPoint, control1: CGPoint, control2: CGPoint)
    case close
}

/// Result of parsing a static SVG `d` path string once into an immutable command buffer.
public typealias GoatSVGPathData = GoatParsedSVGPath

public struct GoatParsedSVGPath: Sendable, Equatable {
    public let commands: [GoatSVGPathCommand]
    public let issues: [String]

    public init(commands: [GoatSVGPathCommand], issues: [String]) {
        self.commands = commands
        self.issues = issues
    }

    /// Builds a SwiftUI `Path` aspect-fit and centered inside `rect` from `viewBox` coordinates.
    public func makePath(viewBox: CGRect, in rect: CGRect) -> Path {
        guard rect.width > 0, rect.height > 0, viewBox.width > 0, viewBox.height > 0 else {
            return Path()
        }
        let scale = min(rect.width / viewBox.width, rect.height / viewBox.height)
        let xOffset = rect.minX + (rect.width - viewBox.width * scale) / 2.0
        let yOffset = rect.minY + (rect.height - viewBox.height * scale) / 2.0

        @inline(__always)
        func map(_ p: CGPoint) -> CGPoint {
            CGPoint(
                x: xOffset + (p.x - viewBox.minX) * scale,
                y: yOffset + (p.y - viewBox.minY) * scale
            )
        }

        var path = Path()
        for command in commands {
            switch command {
            case .move(let pt):
                path.move(to: map(pt))
            case .line(let pt):
                path.addLine(to: map(pt))
            case .quad(let to, let control):
                path.addQuadCurve(to: map(to), control: map(control))
            case .cubic(let to, let c1, let c2):
                path.addCurve(to: map(to), control1: map(c1), control2: map(c2))
            case .close:
                path.closeSubpath()
            }
        }
        return path
    }
}

/// Zero-dependency, spec-compliant SVG path data (`d`) parser supporting `M/m`, `L/l`, `H/h`, `V/v`,
/// `C/c`, `S/s`, `Q/q`, `T/t`, `A/a` (W3C SVG 1.1 F.6.5–F.6.6 arc-to-cubic conversion), and `Z/z`,
/// plus exact primitive lowering (`rect`, `circle`, `ellipse`, `line`) through the same arc-to-cubic core.
public enum GoatSVGPathParser {
    /// Lowers an SVG `<rect x y width height rx ry>` element through the exact arc-to-cubic parser.
    public static func rect(
        x: CGFloat,
        y: CGFloat,
        width: CGFloat,
        height: CGFloat,
        rx rawRx: CGFloat = 0,
        ry rawRy: CGFloat? = nil
    ) -> GoatParsedSVGPath {
        guard width > 0, height > 0 else {
            return GoatParsedSVGPath(commands: [], issues: [])
        }
        let rx = min(max(0, rawRx), width / 2.0)
        let ry = min(max(0, rawRy ?? rx), height / 2.0)
        if rx == 0 || ry == 0 {
            return parse("M\(fmt(x)) \(fmt(y))H\(fmt(x + width))V\(fmt(y + height))H\(fmt(x))Z")
        }
        let x1 = x + rx
        let x2 = x + width - rx
        let x3 = x + width
        let y1 = y + ry
        let y2 = y + height - ry
        let y3 = y + height
        return parse(
            "M\(fmt(x1)) \(fmt(y))" +
            "H\(fmt(x2))" +
            "A\(fmt(rx)) \(fmt(ry)) 0 0 1 \(fmt(x3)) \(fmt(y1))" +
            "V\(fmt(y2))" +
            "A\(fmt(rx)) \(fmt(ry)) 0 0 1 \(fmt(x2)) \(fmt(y3))" +
            "H\(fmt(x1))" +
            "A\(fmt(rx)) \(fmt(ry)) 0 0 1 \(fmt(x)) \(fmt(y2))" +
            "V\(fmt(y1))" +
            "A\(fmt(rx)) \(fmt(ry)) 0 0 1 \(fmt(x1)) \(fmt(y))Z"
        )
    }

    /// Lowers an SVG `<circle cx cy r>` element through the exact W3C arc-to-cubic parser.
    public static func circle(cx: CGFloat, cy: CGFloat, r: CGFloat) -> GoatParsedSVGPath {
        ellipse(cx: cx, cy: cy, rx: r, ry: r)
    }

    /// Lowers an SVG `<ellipse cx cy rx ry>` element through the exact W3C arc-to-cubic parser.
    public static func ellipse(cx: CGFloat, cy: CGFloat, rx: CGFloat, ry: CGFloat) -> GoatParsedSVGPath {
        guard rx > 0, ry > 0 else {
            return GoatParsedSVGPath(commands: [], issues: [])
        }
        return parse(
            "M\(fmt(cx - rx)) \(fmt(cy))" +
            "A\(fmt(rx)) \(fmt(ry)) 0 1 0 \(fmt(cx + rx)) \(fmt(cy))" +
            "A\(fmt(rx)) \(fmt(ry)) 0 1 0 \(fmt(cx - rx)) \(fmt(cy))Z"
        )
    }

    /// Lowers an SVG `<line x1 y1 x2 y2>` element.
    public static func line(x1: CGFloat, y1: CGFloat, x2: CGFloat, y2: CGFloat) -> GoatParsedSVGPath {
        parse("M\(fmt(x1)) \(fmt(y1))L\(fmt(x2)) \(fmt(y2))")
    }

    private static func fmt(_ value: CGFloat) -> String {
        String(Double(value))
    }

    public static func parse(_ d: String) -> GoatParsedSVGPath {
        var scanner = ScannerState(d)
        var commands: [GoatSVGPathCommand] = []
        var issues: [String] = []

        var current = CGPoint.zero
        var subpathStart = CGPoint.zero
        var lastCubicControl: CGPoint?
        var lastQuadControl: CGPoint?
        var activeCommand: UInt8 = 0

        while true {
            scanner.skipSeparators()
            if scanner.isAtEnd { break }

            let byte = scanner.peekByte()
            if Self.isCommandLetter(byte) {
                activeCommand = byte
                scanner.advance()
            } else if activeCommand == 0 {
                issues.append("Unexpected character before first command at offset \(scanner.index)")
                break
            }

            switch activeCommand {
            case UInt8(ascii: "M"), UInt8(ascii: "m"):
                let relative = activeCommand == UInt8(ascii: "m")
                guard let x = scanner.readNumber(), let y = scanner.readNumber() else {
                    issues.append("Truncated move command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let target = relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                commands.append(.move(target))
                current = target
                subpathStart = target
                lastCubicControl = nil
                lastQuadControl = nil
                // SVG spec: subsequent coordinate pairs after M/m are treated as implicit L/l.
                activeCommand = relative ? UInt8(ascii: "l") : UInt8(ascii: "L")

            case UInt8(ascii: "L"), UInt8(ascii: "l"):
                let relative = activeCommand == UInt8(ascii: "l")
                guard let x = scanner.readNumber(), let y = scanner.readNumber() else {
                    issues.append("Truncated line command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let target = relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                commands.append(.line(target))
                current = target
                lastCubicControl = nil
                lastQuadControl = nil

            case UInt8(ascii: "H"), UInt8(ascii: "h"):
                let relative = activeCommand == UInt8(ascii: "h")
                guard let x = scanner.readNumber() else {
                    issues.append("Truncated horizontal line command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let target = CGPoint(x: relative ? current.x + x : x, y: current.y)
                commands.append(.line(target))
                current = target
                lastCubicControl = nil
                lastQuadControl = nil

            case UInt8(ascii: "V"), UInt8(ascii: "v"):
                let relative = activeCommand == UInt8(ascii: "v")
                guard let y = scanner.readNumber() else {
                    issues.append("Truncated vertical line command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let target = CGPoint(x: current.x, y: relative ? current.y + y : y)
                commands.append(.line(target))
                current = target
                lastCubicControl = nil
                lastQuadControl = nil

            case UInt8(ascii: "C"), UInt8(ascii: "c"):
                let relative = activeCommand == UInt8(ascii: "c")
                guard
                    let x1 = scanner.readNumber(), let y1 = scanner.readNumber(),
                    let x2 = scanner.readNumber(), let y2 = scanner.readNumber(),
                    let x = scanner.readNumber(), let y = scanner.readNumber()
                else {
                    issues.append("Truncated cubic command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let c1 = relative ? CGPoint(x: current.x + x1, y: current.y + y1) : CGPoint(x: x1, y: y1)
                let c2 = relative ? CGPoint(x: current.x + x2, y: current.y + y2) : CGPoint(x: x2, y: y2)
                let to = relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                commands.append(.cubic(to: to, control1: c1, control2: c2))
                current = to
                lastCubicControl = c2
                lastQuadControl = nil

            case UInt8(ascii: "S"), UInt8(ascii: "s"):
                let relative = activeCommand == UInt8(ascii: "s")
                guard
                    let x2 = scanner.readNumber(), let y2 = scanner.readNumber(),
                    let x = scanner.readNumber(), let y = scanner.readNumber()
                else {
                    issues.append("Truncated smooth cubic command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let c1: CGPoint
                if let prev = lastCubicControl {
                    c1 = CGPoint(x: 2.0 * current.x - prev.x, y: 2.0 * current.y - prev.y)
                } else {
                    c1 = current
                }
                let c2 = relative ? CGPoint(x: current.x + x2, y: current.y + y2) : CGPoint(x: x2, y: y2)
                let to = relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                commands.append(.cubic(to: to, control1: c1, control2: c2))
                current = to
                lastCubicControl = c2
                lastQuadControl = nil

            case UInt8(ascii: "Q"), UInt8(ascii: "q"):
                let relative = activeCommand == UInt8(ascii: "q")
                guard
                    let x1 = scanner.readNumber(), let y1 = scanner.readNumber(),
                    let x = scanner.readNumber(), let y = scanner.readNumber()
                else {
                    issues.append("Truncated quadratic command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let c = relative ? CGPoint(x: current.x + x1, y: current.y + y1) : CGPoint(x: x1, y: y1)
                let to = relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                commands.append(.quad(to: to, control: c))
                current = to
                lastQuadControl = c
                lastCubicControl = nil

            case UInt8(ascii: "T"), UInt8(ascii: "t"):
                let relative = activeCommand == UInt8(ascii: "t")
                guard let x = scanner.readNumber(), let y = scanner.readNumber() else {
                    issues.append("Truncated smooth quadratic command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let c: CGPoint
                if let prev = lastQuadControl {
                    c = CGPoint(x: 2.0 * current.x - prev.x, y: 2.0 * current.y - prev.y)
                } else {
                    c = current
                }
                let to = relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                commands.append(.quad(to: to, control: c))
                current = to
                lastQuadControl = c
                lastCubicControl = nil

            case UInt8(ascii: "A"), UInt8(ascii: "a"):
                let relative = activeCommand == UInt8(ascii: "a")
                guard
                    let rx = scanner.readNumber(), let ry = scanner.readNumber(),
                    let xAxisRotation = scanner.readNumber(),
                    let largeArcFlag = scanner.readFlag(),
                    let sweepFlag = scanner.readFlag(),
                    let x = scanner.readNumber(), let y = scanner.readNumber()
                else {
                    issues.append("Truncated arc command at offset \(scanner.index)")
                    return GoatParsedSVGPath(commands: commands, issues: issues)
                }
                let to = relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
                commands.append(
                    contentsOf: Self.arcToCubics(
                        from: current,
                        to: to,
                        rx: rx,
                        ry: ry,
                        xAxisRotationDegrees: xAxisRotation,
                        largeArc: largeArcFlag,
                        sweep: sweepFlag
                    )
                )
                current = to
                lastCubicControl = nil
                lastQuadControl = nil

            case UInt8(ascii: "Z"), UInt8(ascii: "z"):
                commands.append(.close)
                current = subpathStart
                lastCubicControl = nil
                lastQuadControl = nil
                activeCommand = 0

            default:
                issues.append("Unsupported command byte \(activeCommand) at offset \(scanner.index)")
                return GoatParsedSVGPath(commands: commands, issues: issues)
            }
        }

        return GoatParsedSVGPath(commands: commands, issues: issues)
    }

    private static func isCommandLetter(_ b: UInt8) -> Bool {
        switch b {
        case UInt8(ascii: "M"), UInt8(ascii: "m"),
             UInt8(ascii: "L"), UInt8(ascii: "l"),
             UInt8(ascii: "H"), UInt8(ascii: "h"),
             UInt8(ascii: "V"), UInt8(ascii: "v"),
             UInt8(ascii: "C"), UInt8(ascii: "c"),
             UInt8(ascii: "S"), UInt8(ascii: "s"),
             UInt8(ascii: "Q"), UInt8(ascii: "q"),
             UInt8(ascii: "T"), UInt8(ascii: "t"),
             UInt8(ascii: "A"), UInt8(ascii: "a"),
             UInt8(ascii: "Z"), UInt8(ascii: "z"):
            return true
        default:
            return false
        }
    }

    /// W3C SVG 1.1 Appendix F.6.5–F.6.6 endpoint-to-center parameterization converted to cubic Beziers.
    private static func arcToCubics(
        from start: CGPoint,
        to end: CGPoint,
        rx rawRx: CGFloat,
        ry rawRy: CGFloat,
        xAxisRotationDegrees: CGFloat,
        largeArc: Bool,
        sweep: Bool
    ) -> [GoatSVGPathCommand] {
        let eps: Double = 1e-9
        let x1 = Double(start.x)
        let y1 = Double(start.y)
        let x2 = Double(end.x)
        let y2 = Double(end.y)

        if abs(x1 - x2) < eps && abs(y1 - y2) < eps {
            return []
        }

        var rx = abs(Double(rawRx))
        var ry = abs(Double(rawRy))
        if rx < eps || ry < eps {
            return [.line(end)]
        }

        let phi = Double(xAxisRotationDegrees) * .pi / 180.0
        let cosPhi = cos(phi)
        let sinPhi = sin(phi)

        let dx2 = (x1 - x2) / 2.0
        let dy2 = (y1 - y2) / 2.0
        let x1p = cosPhi * dx2 + sinPhi * dy2
        let y1p = -sinPhi * dx2 + cosPhi * dy2

        let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry)
        if lambda > 1.0 {
            let root = sqrt(lambda)
            rx *= root
            ry *= root
        }

        let rx2 = rx * rx
        let ry2 = ry * ry
        let x1p2 = x1p * x1p
        let y1p2 = y1p * y1p

        let denom = rx2 * y1p2 + ry2 * x1p2
        guard denom > 0, denom.isFinite else {
            return [.line(end)]
        }

        let num = max(0.0, rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2)
        let sign: Double = (largeArc == sweep) ? -1.0 : 1.0
        let coef = sign * sqrt(num / denom)
        let cxp = coef * (rx * y1p / ry)
        let cyp = -coef * (ry * x1p / rx)

        let midX = (x1 + x2) / 2.0
        let midY = (y1 + y2) / 2.0

        func vectorAngle(_ ux: Double, _ uy: Double, _ vx: Double, _ vy: Double) -> Double {
            let dot = ux * vx + uy * vy
            let mag = sqrt((ux * ux + uy * uy) * (vx * vx + vy * vy))
            guard mag > eps else { return 0.0 }
            let clamped = max(-1.0, min(1.0, dot / mag))
            let angle = acos(clamped)
            return (ux * vy - uy * vx) < 0.0 ? -angle : angle
        }

        let vx1 = (x1p - cxp) / rx
        let vy1 = (y1p - cyp) / ry
        let vx2 = (-x1p - cxp) / rx
        let vy2 = (-y1p - cyp) / ry

        let theta1 = vectorAngle(1.0, 0.0, vx1, vy1)
        var deltaTheta = vectorAngle(vx1, vy1, vx2, vy2)

        if !sweep && deltaTheta > 0.0 {
            deltaTheta -= 2.0 * .pi
        } else if sweep && deltaTheta < 0.0 {
            deltaTheta += 2.0 * .pi
        }

        let segments = max(1, Int(ceil(abs(deltaTheta) / (.pi / 2.0))))
        let step = deltaTheta / Double(segments)

        func mapUnit(_ ux: Double, _ uy: Double) -> CGPoint {
            let ex = rx * ux + cxp
            let ey = ry * uy + cyp
            return CGPoint(
                x: CGFloat(cosPhi * ex - sinPhi * ey + midX),
                y: CGFloat(sinPhi * ex + cosPhi * ey + midY)
            )
        }

        var result: [GoatSVGPathCommand] = []
        result.reserveCapacity(segments)

        for i in 0..<segments {
            let a1 = theta1 + Double(i) * step
            let a2 = a1 + step
            let k = (4.0 / 3.0) * tan(step / 4.0)

            let cos1 = cos(a1)
            let sin1 = sin(a1)
            let cos2 = cos(a2)
            let sin2 = sin(a2)

            let c1 = mapUnit(cos1 - k * sin1, sin1 + k * cos1)
            let c2 = mapUnit(cos2 + k * sin2, sin2 - k * cos2)
            let dest = (i == segments - 1) ? end : mapUnit(cos2, sin2)
            result.append(.cubic(to: dest, control1: c1, control2: c2))
        }

        return result
    }

    private struct ScannerState {
        let bytes: [UInt8]
        var index: Int = 0

        init(_ string: String) {
            self.bytes = Array(string.utf8)
        }

        var isAtEnd: Bool { index >= bytes.count }

        func peekByte() -> UInt8 { bytes[index] }

        mutating func advance() { index += 1 }

        mutating func skipSeparators() {
            while index < bytes.count {
                let b = bytes[index]
                if b == UInt8(ascii: " ") || b == UInt8(ascii: "\t") ||
                    b == UInt8(ascii: "\n") || b == UInt8(ascii: "\r") ||
                    b == UInt8(ascii: ",") {
                    index += 1
                } else {
                    break
                }
            }
        }

        mutating func readFlag() -> Bool? {
            skipSeparators()
            guard index < bytes.count else { return nil }
            let b = bytes[index]
            if b == UInt8(ascii: "0") {
                index += 1
                return false
            }
            if b == UInt8(ascii: "1") {
                index += 1
                return true
            }
            return nil
        }

        mutating func readNumber() -> CGFloat? {
            skipSeparators()
            guard index < bytes.count else { return nil }
            let start = index

            if bytes[index] == UInt8(ascii: "+") || bytes[index] == UInt8(ascii: "-") {
                index += 1
            }

            var sawDigits = false
            while index < bytes.count, bytes[index] >= UInt8(ascii: "0"), bytes[index] <= UInt8(ascii: "9") {
                sawDigits = true
                index += 1
            }

            if index < bytes.count, bytes[index] == UInt8(ascii: ".") {
                index += 1
                while index < bytes.count, bytes[index] >= UInt8(ascii: "0"), bytes[index] <= UInt8(ascii: "9") {
                    sawDigits = true
                    index += 1
                }
            }

            guard sawDigits else {
                index = start
                return nil
            }

            if index < bytes.count, bytes[index] == UInt8(ascii: "e") || bytes[index] == UInt8(ascii: "E") {
                let expMark = index
                index += 1
                if index < bytes.count, bytes[index] == UInt8(ascii: "+") || bytes[index] == UInt8(ascii: "-") {
                    index += 1
                }
                var expDigits = false
                while index < bytes.count, bytes[index] >= UInt8(ascii: "0"), bytes[index] <= UInt8(ascii: "9") {
                    expDigits = true
                    index += 1
                }
                if !expDigits {
                    index = expMark
                }
            }

            guard let token = String(bytes: bytes[start..<index], encoding: .ascii),
                  let value = Double(token),
                  value.isFinite else {
                index = start
                return nil
            }
            return CGFloat(value)
        }
    }
}

// MARK: - Vector Asset Model

public struct GoatVectorGradientStop: Sendable, Equatable {
    public let location: CGFloat
    public let hex: UInt32
    public let opacity: Double

    public init(location: CGFloat, hex: UInt32, opacity: Double = 1.0) {
        self.location = location
        self.hex = hex
        self.opacity = opacity
    }

    var gradientStop: Gradient.Stop {
        Gradient.Stop(color: GoatHexColor(hex: hex).color.opacity(opacity), location: location)
    }
}

public struct GoatVectorOpacityStop: Sendable, Equatable {
    public let location: CGFloat
    public let opacity: Double

    public init(location: CGFloat, opacity: Double) {
        self.location = location
        self.opacity = opacity
    }
}

public struct GoatVectorStrokeStyle: Sendable, Equatable {
    public let lineWidth: CGFloat
    public let lineCap: CGLineCap
    public let lineJoin: CGLineJoin

    public init(
        lineWidth: CGFloat,
        lineCap: CGLineCap = .butt,
        lineJoin: CGLineJoin = .miter
    ) {
        self.lineWidth = lineWidth
        self.lineCap = lineCap
        self.lineJoin = lineJoin
    }
}

public enum GoatVectorBrandFill: Sendable, Equatable {
    /// Suppresses paint on this pass (e.g. `fill="none"` on stroke-only paths).
    case none
    /// Adapts to the active Light/Dark monochrome icon ink.
    case monochromeInk
    /// Adapts between explicit light and dark hex values.
    case adaptive(lightHex: UInt32, darkHex: UInt32, opacity: Double = 1.0)
    /// Fixed official brand hex color.
    case fixed(hex: UInt32, opacity: Double = 1.0)
    /// Linear gradient expressed in viewBox coordinates.
    case linearGradient(start: CGPoint, end: CGPoint, stops: [GoatVectorGradientStop])
    /// Adaptive linear gradient whose stops tint an adaptive Light/Dark hex with per-stop opacities.
    case adaptiveLinearGradient(
        start: CGPoint,
        end: CGPoint,
        lightHex: UInt32,
        darkHex: UInt32,
        stopOpacities: [GoatVectorOpacityStop]
    )
    /// Radial gradient expressed in viewBox coordinates.
    case radialGradient(center: CGPoint, radius: CGFloat, stops: [GoatVectorGradientStop])
}

public struct GoatVectorLayer: Sendable, Equatable {
    /// Exact verbatim SVG `d` string when parsed from path data (`nil` for lowered primitives).
    public let rawPathData: String?
    public let parsedPath: GoatParsedSVGPath
    public let fillRuleEvenOdd: Bool
    public let fillOpacity: Double
    public let monochromeOpacity: Double
    public let brandFill: GoatVectorBrandFill
    public let stroke: GoatVectorStrokeStyle?
    public let brandStroke: GoatVectorBrandFill?
    public let monochromeStrokeOpacity: Double

    public init(
        d: String,
        fillRuleEvenOdd: Bool = false,
        fillOpacity: Double = 1.0,
        monochromeOpacity: Double? = nil,
        brandFill: GoatVectorBrandFill = .monochromeInk,
        stroke: GoatVectorStrokeStyle? = nil,
        brandStroke: GoatVectorBrandFill? = nil,
        monochromeStrokeOpacity: Double? = nil
    ) {
        self.rawPathData = d
        self.parsedPath = GoatSVGPathParser.parse(d)
        self.fillRuleEvenOdd = fillRuleEvenOdd
        let hasFill = brandFill != .none
        self.fillOpacity = hasFill ? fillOpacity : 0.0
        self.monochromeOpacity = monochromeOpacity ?? (hasFill ? fillOpacity : 0.0)
        self.brandFill = brandFill
        self.stroke = stroke
        self.brandStroke = stroke != nil ? (brandStroke ?? .monochromeInk) : nil
        self.monochromeStrokeOpacity = monochromeStrokeOpacity ?? (stroke != nil ? 1.0 : 0.0)
    }

    public init(
        parsedPath: GoatParsedSVGPath,
        rawPathData: String? = nil,
        fillRuleEvenOdd: Bool = false,
        fillOpacity: Double = 1.0,
        monochromeOpacity: Double? = nil,
        brandFill: GoatVectorBrandFill = .monochromeInk,
        stroke: GoatVectorStrokeStyle? = nil,
        brandStroke: GoatVectorBrandFill? = nil,
        monochromeStrokeOpacity: Double? = nil
    ) {
        self.rawPathData = rawPathData
        self.parsedPath = parsedPath
        self.fillRuleEvenOdd = fillRuleEvenOdd
        let hasFill = brandFill != .none
        self.fillOpacity = hasFill ? fillOpacity : 0.0
        self.monochromeOpacity = monochromeOpacity ?? (hasFill ? fillOpacity : 0.0)
        self.brandFill = brandFill
        self.stroke = stroke
        self.brandStroke = stroke != nil ? (brandStroke ?? .monochromeInk) : nil
        self.monochromeStrokeOpacity = monochromeStrokeOpacity ?? (stroke != nil ? 1.0 : 0.0)
    }
}

public struct GoatSVGVectorAsset: Sendable, Equatable {
    public let viewBox: CGRect
    public let layers: [GoatVectorLayer]
    /// Optional combined even-odd cutout layer for monochrome rendering (e.g. Telegram circle + plane).
    public let monochromeCutout: GoatParsedSVGPath?

    public init(
        viewBox: CGRect,
        layers: [GoatVectorLayer],
        monochromeCutout: GoatParsedSVGPath? = nil
    ) {
        self.viewBox = viewBox
        self.layers = layers
        self.monochromeCutout = monochromeCutout
    }

    public var parseIssues: [String] {
        var all = layers.flatMap { $0.parsedPath.issues }
        if let cutout = monochromeCutout {
            all.append(contentsOf: cutout.issues)
        }
        return all
    }

    /// Combines all monochrome-visible filled and stroked layers into a single SwiftUI `Path`.
    /// Stroke-only layers are expanded via `.strokedPath(...)` so hollow outlines stay hollow.
    public func combinedMonochromePath(in rect: CGRect) -> Path {
        guard rect.width > 0, rect.height > 0, viewBox.width > 0, viewBox.height > 0 else {
            return Path()
        }
        if let cutout = monochromeCutout {
            return cutout.makePath(viewBox: viewBox, in: rect)
        }
        let scale = min(rect.width / viewBox.width, rect.height / viewBox.height)
        var combined = Path()
        for layer in layers {
            let raw = layer.parsedPath.makePath(viewBox: viewBox, in: rect)
            if layer.brandFill != .none, layer.monochromeOpacity > 0 {
                combined.addPath(raw)
            }
            if let stroke = layer.stroke, layer.monochromeStrokeOpacity > 0 {
                let style = StrokeStyle(
                    lineWidth: max(0.01, stroke.lineWidth * scale),
                    lineCap: stroke.lineCap,
                    lineJoin: stroke.lineJoin
                )
                combined.addPath(raw.strokedPath(style))
            }
        }
        return combined
    }
}

// MARK: - Canonical Provider & Channel Enums

/// Canonical GOAT 2 provider vector glyphs ported verbatim from `@goat2/provider-icons` and
/// `packages/goat2-client/src/provider-meta/clients.ts`.
public enum GoatProviderKind: String, CaseIterable, Sendable, Equatable, Hashable {
    case codex
    case claude
    case grok
    case antigravity
    case gemini
    case opencode
    case pi
    case muse
    case fx
    case acp
    case omo
    case mhc
    case devin
    case aside
    case generic

    public var displayName: String {
        switch self {
        case .codex: return "OpenAI"
        case .claude: return "Claude"
        case .grok: return "Grok"
        case .antigravity: return "Antigravity"
        case .gemini: return "Gemini"
        case .opencode: return "OpenCode"
        case .pi: return "Pi"
        case .muse: return "Muse"
        case .fx: return "fx"
        case .acp: return "ACP"
        case .omo: return "OmO"
        case .mhc: return "mhc"
        case .devin: return "Devin"
        case .aside: return "Aside"
        case .generic: return GoatL10n.sourceText("Provider")
        }
    }

    /// Resolves any provider driver ID, display label, or alias to its canonical vector glyph kind.
    /// Unknown or empty strings fall back cleanly to `.generic` (never crashes, never initials).
    public static func resolve(_ raw: String?) -> GoatProviderKind {
        guard let raw else { return .generic }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return .generic }

        let lowered = trimmed.lowercased()
        let compact = lowered.unicodeScalars.filter { CharacterSet.alphanumerics.contains($0) }.map(String.init).joined()
        let strippedCompact = Self.stripTrailingDigits(compact)
        if Self.retiredCompacts.contains(compact) || Self.retiredCompacts.contains(strippedCompact) { return .generic }
        if let exact = Self.exactAliasMap[compact] ?? Self.exactAliasMap[strippedCompact] {
            return exact
        }

        let tokens = lowered
            .components(separatedBy: CharacterSet.alphanumerics.inverted)
            .filter { !$0.isEmpty }
        var matchedAcp = false
        for token in tokens {
            let strippedToken = Self.stripTrailingDigits(token)
            if let matched = Self.tokenAliasMap[token] ?? Self.tokenAliasMap[strippedToken] {
                if matched == .acp {
                    matchedAcp = true
                } else {
                    return matched
                }
            }
        }
        return matchedAcp ? .acp : .generic
    }

    private static let retiredCompacts: Set<String> = [
        "cursor", "cursorcloud", "cursoragent", "geminicli", "acpregistrygemini",
    ]

    private static func stripTrailingDigits(_ value: String) -> String {
        var end = value.endIndex
        while end > value.startIndex {
            let prev = value.index(before: end)
            if value[prev].isASCII && value[prev].isNumber {
                end = prev
            } else {
                break
            }
        }
        return String(value[..<end])
    }

    private static let exactAliasMap: [String: GoatProviderKind] = [
        "codex": .codex,
        "codexcli": .codex,
        "openai": .codex,
        "openaicodex": .codex,
        "chatgpt": .codex,
        "gpt": .codex,
        "claude": .claude,
        "claudeagent": .claude,
        "claudecloud": .claude,
        "claudecode": .claude,
        "anthropic": .claude,
        "grok": .grok,
        "grokbuild": .grok,
        "xai": .grok,
        "antigravity": .antigravity,
        "agy": .antigravity,
        "gemini": .gemini,
        "geminiagent": .gemini,
        "google": .gemini,
        "googleai": .gemini,
        "opencode": .opencode,
        "opencodev2": .opencode,
        "pi": .pi,
        "piacp": .pi,
        "ohmypi": .pi,
        "muse": .muse,
        "musecode": .muse,
        "meta": .muse,
        "fx": .fx,
        "acp": .acp,
        "acpregistry": .acp,
        "omo": .omo,
        "mhc": .mhc,
        "devin": .devin,
        "devincloud": .devin,
        "aside": .aside,
    ]

    private static let tokenAliasMap: [String: GoatProviderKind] = [
        "codex": .codex,
        "codexcli": .codex,
        "openai": .codex,
        "openaicodex": .codex,
        "chatgpt": .codex,
        "gpt": .codex,
        "claude": .claude,
        "claudeagent": .claude,
        "claudecloud": .claude,
        "claudecode": .claude,
        "anthropic": .claude,
        "grok": .grok,
        "grokbuild": .grok,
        "xai": .grok,
        "antigravity": .antigravity,
        "agy": .antigravity,
        "gemini": .gemini,
        "geminiagent": .gemini,
        "google": .gemini,
        "googleai": .gemini,
        "opencode": .opencode,
        "opencodev2": .opencode,
        "pi": .pi,
        "piacp": .pi,
        "ohmypi": .pi,
        "muse": .muse,
        "musecode": .muse,
        "fx": .fx,
        "acp": .acp,
        "acpregistry": .acp,
        "omo": .omo,
        "mhc": .mhc,
        "devin": .devin,
        "devincloud": .devin,
        "aside": .aside,
    ]

    public var vectorAsset: GoatSVGVectorAsset {
        GoatProviderVectorCatalog.asset(for: self)
    }
}

/// Canonical GOAT 2 messaging channel brand glyphs ported verbatim from `MobileBotSvgChips.tsx`.
public enum GoatChannelKind: String, CaseIterable, Sendable, Equatable, Hashable {
    case slack
    case discord
    case telegram

    public var displayName: String {
        switch self {
        case .slack: return "Slack"
        case .discord: return "Discord"
        case .telegram: return "Telegram"
        }
    }

    public static func resolve(_ raw: String?) -> GoatChannelKind? {
        guard let raw else { return nil }
        let normalized = raw
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        switch normalized {
        case "slack": return .slack
        case "discord": return .discord
        case "telegram": return .telegram
        default: return nil
        }
    }

    public var vectorAsset: GoatSVGVectorAsset {
        GoatChannelVectorCatalog.asset(for: self)
    }
}

// MARK: - SwiftUI Shapes

/// Pure SwiftUI `Shape` for any single `GoatParsedSVGPath` scaled inside `viewBox`.
public struct GoatSVGPathShape: Shape {
    public let parsedPath: GoatParsedSVGPath
    public let viewBox: CGRect

    public init(parsedPath: GoatParsedSVGPath, viewBox: CGRect) {
        self.parsedPath = parsedPath
        self.viewBox = viewBox
    }

    public func path(in rect: CGRect) -> Path {
        parsedPath.makePath(viewBox: viewBox, in: rect)
    }
}

/// Pure SwiftUI `Shape` combining all vector subpaths of a `GoatProviderKind` scaled cleanly to `rect`.
public struct GoatProviderGlyphShape: Shape {
    public let provider: GoatProviderKind

    public init(provider: GoatProviderKind) {
        self.provider = provider
    }

    public init(provider raw: String?) {
        self.provider = GoatProviderKind.resolve(raw)
    }

    public func path(in rect: CGRect) -> Path {
        provider.vectorAsset.combinedMonochromePath(in: rect)
    }
}

/// Pure SwiftUI `Shape` combining all vector subpaths of a `GoatChannelKind` scaled cleanly to `rect`.
public struct GoatChannelGlyphShape: Shape {
    public let channel: GoatChannelKind

    public init(channel: GoatChannelKind) {
        self.channel = channel
    }

    public func path(in rect: CGRect) -> Path {
        channel.vectorAsset.combinedMonochromePath(in: rect)
    }
}

// MARK: - SwiftUI Views

/// Renders an official GOAT 2 provider vector mark at any point size (`14pt`, `16pt`, `18pt`, `20pt`, `24pt`).
///
/// Defaults to `.monochrome` template rendering (`DESIGN.md` `PHIL-03`), inheriting `.foregroundStyle(...)`
/// cleanly across Light and Dark themes. Decorative by default when placed beside a provider or model label.
public struct GoatProviderGlyph: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public let kind: GoatProviderKind
    public let size: CGFloat
    public let renderingMode: GoatGlyphRenderingMode
    public let isDecorative: Bool
    private let explicitAccessibilityLabel: String?

    public init(
        kind: GoatProviderKind,
        size: CGFloat = 16,
        renderingMode: GoatGlyphRenderingMode = .monochrome,
        decorative: Bool = true,
        accessibilityLabel: String? = nil
    ) {
        self.kind = kind
        self.size = size
        self.renderingMode = renderingMode
        self.isDecorative = decorative
        self.explicitAccessibilityLabel = accessibilityLabel
    }

    public init(
        provider raw: String?,
        size: CGFloat = 16,
        renderingMode: GoatGlyphRenderingMode = .monochrome,
        decorative: Bool = true,
        accessibilityLabel: String? = nil
    ) {
        self.init(
            kind: GoatProviderKind.resolve(raw),
            size: size,
            renderingMode: renderingMode,
            decorative: decorative,
            accessibilityLabel: accessibilityLabel
        )
    }

    public var resolvedAccessibilityLabel: String {
        explicitAccessibilityLabel ?? kind.displayName
    }

    public var body: some View {
        let base = GoatVectorAssetView(
            asset: kind.vectorAsset,
            size: size,
            renderingMode: renderingMode,
            palette: palette,
            colorScheme: colorScheme
        )
        if isDecorative {
            base.accessibilityHidden(true)
        } else {
            base
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(resolvedAccessibilityLabel)
                .accessibilityAddTraits(.isImage)
        }
    }
}

/// Renders an official Slack, Discord, or Telegram vector mark at any point size (`14pt`–`24pt`).
///
/// Defaults to `.monochrome` template rendering (`DESIGN.md` `PHIL-03`), with Telegram using a clean
/// even-odd cutout so the paper plane stays crisp on any background.
public struct GoatChannelGlyph: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public let channel: GoatChannelKind
    public let size: CGFloat
    public let renderingMode: GoatGlyphRenderingMode
    public let isDecorative: Bool
    private let explicitAccessibilityLabel: String?

    public init(
        channel: GoatChannelKind,
        size: CGFloat = 16,
        renderingMode: GoatGlyphRenderingMode = .monochrome,
        decorative: Bool = true,
        accessibilityLabel: String? = nil
    ) {
        self.channel = channel
        self.size = size
        self.renderingMode = renderingMode
        self.isDecorative = decorative
        self.explicitAccessibilityLabel = accessibilityLabel
    }

    public var resolvedAccessibilityLabel: String {
        explicitAccessibilityLabel ?? channel.displayName
    }

    public var body: some View {
        let base = GoatVectorAssetView(
            asset: channel.vectorAsset,
            size: size,
            renderingMode: renderingMode,
            palette: palette,
            colorScheme: colorScheme
        )
        if isDecorative {
            base.accessibilityHidden(true)
        } else {
            base
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(resolvedAccessibilityLabel)
                .accessibilityAddTraits(.isImage)
        }
    }
}

internal struct GoatVectorAssetView: View {
    let asset: GoatSVGVectorAsset
    let size: CGFloat
    let renderingMode: GoatGlyphRenderingMode
    let palette: GoatColorPalette
    let colorScheme: ColorScheme

    private var aspectFitScale: CGFloat {
        guard size > 0, asset.viewBox.width > 0, asset.viewBox.height > 0 else { return 0 }
        return min(size / asset.viewBox.width, size / asset.viewBox.height)
    }

    var body: some View {
        ZStack {
            switch renderingMode {
            case .monochrome:
                if let cutout = asset.monochromeCutout {
                    GoatSVGPathShape(parsedPath: cutout, viewBox: asset.viewBox)
                        .fill(style: FillStyle(eoFill: true))
                } else {
                    ForEach(Array(asset.layers.enumerated()), id: \.offset) { _, layer in
                        monochromeLayer(layer)
                    }
                }
            case .brand:
                ForEach(Array(asset.layers.enumerated()), id: \.offset) { _, layer in
                    brandLayer(layer)
                }
            }
        }
        .frame(width: size, height: size)
    }

    @ViewBuilder
    private func monochromeLayer(_ layer: GoatVectorLayer) -> some View {
        let shape = GoatSVGPathShape(parsedPath: layer.parsedPath, viewBox: asset.viewBox)
        if layer.brandFill != .none, layer.monochromeOpacity > 0 {
            if case .adaptiveLinearGradient(let start, let end, _, _, let stopOpacities) = layer.brandFill {
                let startUnit = unitPoint(for: start, viewBox: asset.viewBox)
                let endUnit = unitPoint(for: end, viewBox: asset.viewBox)
                shape
                    .fill(style: FillStyle(eoFill: layer.fillRuleEvenOdd))
                    .opacity(layer.monochromeOpacity)
                    .mask(
                        LinearGradient(
                            stops: stopOpacities.map {
                                Gradient.Stop(color: Color.black.opacity($0.opacity), location: $0.location)
                            },
                            startPoint: startUnit,
                            endPoint: endUnit
                        )
                    )
            } else {
                shape
                    .fill(style: FillStyle(eoFill: layer.fillRuleEvenOdd))
                    .opacity(layer.monochromeOpacity)
            }
        }
        if let stroke = layer.stroke, layer.monochromeStrokeOpacity > 0, aspectFitScale > 0 {
            shape
                .stroke(
                    style: StrokeStyle(
                        lineWidth: stroke.lineWidth * aspectFitScale,
                        lineCap: stroke.lineCap,
                        lineJoin: stroke.lineJoin
                    )
                )
                .opacity(layer.monochromeStrokeOpacity)
        }
    }

    @ViewBuilder
    private func brandLayer(_ layer: GoatVectorLayer) -> some View {
        let shape = GoatSVGPathShape(parsedPath: layer.parsedPath, viewBox: asset.viewBox)
        if layer.brandFill != .none, layer.fillOpacity > 0 {
            brandFilled(shape: shape, fill: layer.brandFill, fillRuleEvenOdd: layer.fillRuleEvenOdd, opacity: layer.fillOpacity)
        }
        if let stroke = layer.stroke, let brandStroke = layer.brandStroke, brandStroke != .none, aspectFitScale > 0 {
            let strokeStyle = StrokeStyle(
                lineWidth: stroke.lineWidth * aspectFitScale,
                lineCap: stroke.lineCap,
                lineJoin: stroke.lineJoin
            )
            brandStroked(shape: shape, paint: brandStroke, strokeStyle: strokeStyle)
        }
    }

    @ViewBuilder
    private func brandFilled(
        shape: GoatSVGPathShape,
        fill: GoatVectorBrandFill,
        fillRuleEvenOdd: Bool,
        opacity: Double
    ) -> some View {
        let style = FillStyle(eoFill: fillRuleEvenOdd)
        switch fill {
        case .none:
            EmptyView()
        case .monochromeInk:
            shape.fill(palette.icon.color.opacity(opacity), style: style)
        case .adaptive(let lightHex, let darkHex, let baseOpacity):
            let color = colorScheme == .dark ? GoatHexColor(hex: darkHex).color : GoatHexColor(hex: lightHex).color
            shape.fill(color.opacity(baseOpacity * opacity), style: style)
        case .fixed(let hex, let baseOpacity):
            shape.fill(GoatHexColor(hex: hex).color.opacity(baseOpacity * opacity), style: style)
        case .linearGradient(let start, let end, let stops):
            let startUnit = unitPoint(for: start, viewBox: asset.viewBox)
            let endUnit = unitPoint(for: end, viewBox: asset.viewBox)
            shape.fill(
                LinearGradient(
                    stops: stops.map(\.gradientStop),
                    startPoint: startUnit,
                    endPoint: endUnit
                ),
                style: style
            )
            .opacity(opacity)
        case .adaptiveLinearGradient(let start, let end, let lightHex, let darkHex, let stopOpacities):
            let startUnit = unitPoint(for: start, viewBox: asset.viewBox)
            let endUnit = unitPoint(for: end, viewBox: asset.viewBox)
            let baseColor = colorScheme == .dark ? GoatHexColor(hex: darkHex).color : GoatHexColor(hex: lightHex).color
            shape.fill(
                LinearGradient(
                    stops: stopOpacities.map {
                        Gradient.Stop(color: baseColor.opacity($0.opacity), location: $0.location)
                    },
                    startPoint: startUnit,
                    endPoint: endUnit
                ),
                style: style
            )
            .opacity(opacity)
        case .radialGradient(let center, let radius, let stops):
            let centerUnit = unitPoint(for: center, viewBox: asset.viewBox)
            let scaledRadius = radius * aspectFitScale
            shape.fill(
                RadialGradient(
                    stops: stops.map(\.gradientStop),
                    center: centerUnit,
                    startRadius: 0,
                    endRadius: scaledRadius
                ),
                style: style
            )
            .opacity(opacity)
        }
    }

    @ViewBuilder
    private func brandStroked(
        shape: GoatSVGPathShape,
        paint: GoatVectorBrandFill,
        strokeStyle: StrokeStyle
    ) -> some View {
        switch paint {
        case .none:
            EmptyView()
        case .monochromeInk:
            shape.stroke(palette.icon.color, style: strokeStyle)
        case .adaptive(let lightHex, let darkHex, let opacity):
            let color = colorScheme == .dark ? GoatHexColor(hex: darkHex).color : GoatHexColor(hex: lightHex).color
            shape.stroke(color.opacity(opacity), style: strokeStyle)
        case .fixed(let hex, let opacity):
            shape.stroke(GoatHexColor(hex: hex).color.opacity(opacity), style: strokeStyle)
        case .linearGradient(let start, let end, let stops):
            let startUnit = unitPoint(for: start, viewBox: asset.viewBox)
            let endUnit = unitPoint(for: end, viewBox: asset.viewBox)
            shape.stroke(
                LinearGradient(
                    stops: stops.map(\.gradientStop),
                    startPoint: startUnit,
                    endPoint: endUnit
                ),
                style: strokeStyle
            )
        case .adaptiveLinearGradient(let start, let end, let lightHex, let darkHex, let stopOpacities):
            let startUnit = unitPoint(for: start, viewBox: asset.viewBox)
            let endUnit = unitPoint(for: end, viewBox: asset.viewBox)
            let baseColor = colorScheme == .dark ? GoatHexColor(hex: darkHex).color : GoatHexColor(hex: lightHex).color
            shape.stroke(
                LinearGradient(
                    stops: stopOpacities.map {
                        Gradient.Stop(color: baseColor.opacity($0.opacity), location: $0.location)
                    },
                    startPoint: startUnit,
                    endPoint: endUnit
                ),
                style: strokeStyle
            )
        case .radialGradient(let center, let radius, let stops):
            let centerUnit = unitPoint(for: center, viewBox: asset.viewBox)
            let scaledRadius = radius * aspectFitScale
            shape.stroke(
                RadialGradient(
                    stops: stops.map(\.gradientStop),
                    center: centerUnit,
                    startRadius: 0,
                    endRadius: scaledRadius
                ),
                style: strokeStyle
            )
        }
    }

    private func unitPoint(for point: CGPoint, viewBox: CGRect) -> UnitPoint {
        guard viewBox.width > 0, viewBox.height > 0 else { return .center }
        let scale = min(1.0 / viewBox.width, 1.0 / viewBox.height)
        let xOffset = (1.0 - viewBox.width * scale) / 2.0
        let yOffset = (1.0 - viewBox.height * scale) / 2.0
        return UnitPoint(
            x: xOffset + (point.x - viewBox.minX) * scale,
            y: yOffset + (point.y - viewBox.minY) * scale
        )
    }
}

// MARK: - Ground-Truth Static Vector Catalogs (Parsed Once)

private enum GoatProviderVectorCatalog {
    // Ground truth: packages/provider-icons/src/Icons.tsx (OpenAI) & assets/codex.svg
    static let codex = GoatSVGVectorAsset(
        viewBox: CGRect(x: 100, y: 100, width: 411, height: 411),
        layers: [
            GoatVectorLayer(
                d: "M252.794 108.802C289.191 99.0484 326.265 110.305 351.148 135.135C385.113 126.072 422.85 134.862 449.492 161.505C476.136 188.149 484.925 225.888 475.862 259.85V259.854C500.696 284.735 511.95 321.81 502.198 358.207C492.447 394.602 464.161 421.084 430.215 430.217C421.083 464.162 394.603 492.448 358.206 502.199C321.812 511.951 284.734 500.693 259.852 475.864C225.887 484.927 188.15 476.137 161.507 449.495C134.864 422.851 126.073 385.111 135.136 351.149C110.304 326.266 99.0496 289.192 108.801 252.795C118.552 216.4 146.84 189.918 180.784 180.785C189.917 146.841 216.396 118.553 252.794 108.802ZM374.292 407.145C374.292 411.271 372.092 415.086 368.517 417.148L283.723 466.102C302.487 480.585 327.555 486.459 352.217 479.852C386.997 470.532 410.068 439.312 410.555 405.006V317.717C410.555 315.08 409.125 312.621 406.843 311.303L374.292 292.509V407.145ZM251.868 415.897C248.296 417.959 243.893 417.959 240.317 415.897L155.526 366.942C152.366 390.436 159.811 415.08 177.866 433.136H177.863C203.325 458.594 241.896 462.962 271.85 446.232L347.449 402.586C349.735 401.268 351.148 398.8 351.148 396.163V358.579L251.868 415.897ZM368.602 220.628C366.319 219.309 363.474 219.318 361.191 220.637L328.641 239.431L427.921 296.749C431.496 298.811 433.697 302.627 433.697 306.752V404.661C455.622 395.654 473.244 376.881 479.851 352.218C489.169 317.442 473.668 281.85 444.201 264.274L368.602 220.628ZM177.303 206.34C155.377 215.348 137.756 234.122 131.148 258.783C121.832 293.561 137.331 329.153 166.799 346.727L242.398 390.373C244.68 391.692 247.525 391.684 249.807 390.366L282.357 371.572L183.078 314.253C179.504 312.189 177.303 308.375 177.303 304.251V206.34ZM259.849 279.145V331.858L305.5 358.213L351.15 331.858V279.145L305.5 252.789L259.849 279.145ZM327.276 144.9C308.512 130.418 283.445 124.543 258.782 131.15C224.002 140.471 200.931 171.691 200.445 205.995V293.286C200.445 295.923 201.875 298.381 204.158 299.7L236.707 318.493V203.856C236.707 199.731 238.909 195.916 242.483 193.853L327.276 144.9ZM433.137 177.867C407.675 152.407 369.103 148.038 339.149 164.769L263.55 208.415C261.265 209.734 259.852 212.202 259.852 214.838V252.423L359.132 195.105C362.703 193.041 367.108 193.041 370.682 195.105L455.473 244.06C458.635 220.567 451.189 195.922 433.135 177.867H433.137Z",
                fillRuleEvenOdd: true,
                brandFill: .adaptive(lightHex: 0x000000, darkHex: 0xFFFFFF)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/Icons.tsx (ClaudeAI)
    static let claude = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 256, height: 257),
        layers: [
            GoatVectorLayer(
                d: "m50.228 170.321 50.357-28.257.843-2.463-.843-1.361h-2.462l-8.426-.518-28.775-.778-24.952-1.037-24.175-1.296-6.092-1.297L0 125.796l.583-3.759 5.12-3.434 7.324.648 16.202 1.101 24.304 1.685 17.629 1.037 26.118 2.722h4.148l.583-1.685-1.426-1.037-1.101-1.037-25.147-17.045-27.22-18.017-14.258-10.37-7.713-5.25-3.888-4.925-1.685-10.758 7-7.713 9.397.649 2.398.648 9.527 7.323 20.35 15.75L94.817 91.9l3.889 3.24 1.555-1.102.195-.777-1.75-2.917-14.453-26.118-15.425-26.572-6.87-11.018-1.814-6.61c-.648-2.723-1.102-4.991-1.102-7.778l7.972-10.823L71.42 0 82.05 1.426l4.472 3.888 6.61 15.101 10.694 23.786 16.591 32.34 4.861 9.592 2.592 8.879.973 2.722h1.685v-1.556l1.36-18.211 2.528-22.36 2.463-28.776.843-8.1 4.018-9.722 7.971-5.25 6.222 2.981 5.12 7.324-.713 4.73-3.046 19.768-5.962 30.98-3.889 20.739h2.268l2.593-2.593 10.499-13.934 17.628-22.036 7.778-8.749 9.073-9.657 5.833-4.601h11.018l8.1 12.055-3.628 12.443-11.342 14.388-9.398 12.184-13.48 18.147-8.426 14.518.778 1.166 2.01-.194 30.46-6.481 16.462-2.982 19.637-3.37 8.88 4.148.971 4.213-3.5 8.62-20.998 5.184-24.628 4.926-36.682 8.685-.454.324.519.648 16.526 1.555 7.065.389h17.304l32.21 2.398 8.426 5.574 5.055 6.805-.843 5.184-12.962 6.611-17.498-4.148-40.83-9.721-14-3.5h-1.944v1.167l11.666 11.406 21.387 19.314 26.767 24.887 1.36 6.157-3.434 4.86-3.63-.518-23.526-17.693-9.073-7.972-20.545-17.304h-1.36v1.814l4.73 6.935 25.017 37.59 1.296 11.536-1.814 3.76-6.481 2.268-7.13-1.297-14.647-20.544-15.1-23.138-12.185-20.739-1.49.843-7.194 77.448-3.37 3.953-7.778 2.981-6.48-4.925-3.436-7.972 3.435-15.749 4.148-20.544 3.37-16.333 3.046-20.285 1.815-6.74-.13-.454-1.49.194-15.295 20.999-23.267 31.433-18.406 19.702-4.407 1.75-7.648-3.954.713-7.064 4.277-6.286 25.47-32.405 15.36-20.092 9.917-11.6-.065-1.686h-.583L44.07 198.125l-12.055 1.555-5.185-4.86.648-7.972 2.463-2.593 20.35-13.999-.064.065Z",
                brandFill: .fixed(hex: 0xD97757)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (grokIcon)
    static let grok = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
        layers: [
            GoatVectorLayer(
                d: "M9.26905 15.284L17.2479 9.36086C17.6391 9.07047 18.1981 9.18374 18.3845 9.63478C19.3655 12.0135 18.9272 14.8721 16.9755 16.8349C15.0238 18.7976 12.3082 19.228 9.8261 18.2477L7.1146 19.5102C11.0037 22.1834 15.7263 21.5223 18.6774 18.5525C21.0182 16.1985 21.7432 12.9897 21.0653 10.0961L21.0714 10.1023C20.0884 5.85143 21.3131 4.15233 23.8218 0.677913C23.8812 0.595532 23.9406 0.513151 24 0.428711L20.6987 3.74866V3.73836L9.267 15.2861",
                brandFill: .adaptive(lightHex: 0x0F0F0F, darkHex: 0xF5F5F5)
            ),
            GoatVectorLayer(
                d: "M7.62249 16.7237C4.83113 14.0422 5.3124 9.89222 7.69417 7.49905C9.45541 5.72786 12.341 5.00497 14.86 6.06768L17.5653 4.81138C17.0779 4.45714 16.4533 4.07613 15.7365 3.80839C12.4966 2.46764 8.6178 3.13492 5.98413 5.78141C3.45081 8.32904 2.65415 12.2463 4.02219 15.5889C5.04412 18.0871 3.36889 19.8541 1.68137 21.6377C1.08337 22.2699 0.483318 22.9022 0 23.5716L7.62045 16.7257",
                brandFill: .adaptive(lightHex: 0x0F0F0F, darkHex: 0xF5F5F5)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/antigravityMark.ts (antigravityMark)
    static let antigravity: GoatSVGVectorAsset = {
        let d = "M21.751 22.607c1.34 1.005 3.35.335 1.508-1.508C17.73 15.74 18.904 1 12.037 1 5.17 1 6.342 15.74.815 21.1c-2.01 2.009.167 2.511 1.507 1.506 5.192-3.517 4.857-9.714 9.715-9.714 4.857 0 4.522 6.197 9.714 9.715z"
        return GoatSVGVectorAsset(
            viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
            layers: [
                GoatVectorLayer(
                    d: d,
                    monochromeOpacity: 1.0,
                    brandFill: .linearGradient(
                        start: CGPoint(x: 4, y: 0),
                        end: CGPoint(x: 20, y: 0),
                        stops: [
                            GoatVectorGradientStop(location: 0.0, hex: 0x00B95C),
                            GoatVectorGradientStop(location: 0.3, hex: 0xC8D932),
                            GoatVectorGradientStop(location: 0.5, hex: 0xFBBC04),
                            GoatVectorGradientStop(location: 0.66, hex: 0xF9772E),
                            GoatVectorGradientStop(location: 0.84, hex: 0xFC413D),
                        ]
                    )
                ),
                GoatVectorLayer(
                    d: d,
                    monochromeOpacity: 0.0,
                    brandFill: .linearGradient(
                        start: CGPoint(x: 12, y: 3.5),
                        end: CGPoint(x: 12, y: 13.5),
                        stops: [
                            GoatVectorGradientStop(location: 0.0, hex: 0x3186FF, opacity: 0.0),
                            GoatVectorGradientStop(location: 1.0, hex: 0x3186FF, opacity: 1.0),
                        ]
                    )
                ),
                GoatVectorLayer(
                    d: d,
                    monochromeOpacity: 0.0,
                    brandFill: .radialGradient(
                        center: CGPoint(x: 1, y: 23.5),
                        radius: 6,
                        stops: [
                            GoatVectorGradientStop(location: 0.0, hex: 0x749BFF, opacity: 1.0),
                            GoatVectorGradientStop(location: 1.0, hex: 0x749BFF, opacity: 0.0),
                        ]
                    )
                ),
            ]
        )
    }()

    // Only the phones draw this mark (the web's went with Gemini CLI). Keep it the same as GoatProviderGlyph.kt.
    static let gemini = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
        layers: [
            GoatVectorLayer(
                d: "M12 2c.6 5.1 4.9 9.4 10 10-5.1.6-9.4 4.9-10 10-.6-5.1-4.9-9.4-10-10 5.1-.6 9.4-4.9 10-10Z",
                brandFill: .fixed(hex: 0x4285F4)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (opencodeIcon) & assets/opencode.svg
    static let opencode = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 32, height: 40),
        layers: [
            GoatVectorLayer(
                d: "M24 32H8V16H24V32Z",
                monochromeOpacity: 0.32,
                brandFill: .adaptive(lightHex: 0xCFCECD, darkHex: 0x4B4646)
            ),
            GoatVectorLayer(
                d: "M24 8H8V32H24V8ZM32 40H0V0H32V40Z",
                fillRuleEvenOdd: false,
                brandFill: .adaptive(lightHex: 0x211E1E, darkHex: 0xF1ECEC)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (piIcon) & assets/pi.svg
    static let pi = GoatSVGVectorAsset(
        viewBox: CGRect(x: 165.29, y: 165.29, width: 469.43, height: 469.43),
        layers: [
            GoatVectorLayer(
                d: "M165.29 165.29H517.36V400H400V517.36H282.65V634.72H165.29ZM282.65 282.65V400H400V282.65Z",
                fillRuleEvenOdd: true,
                brandFill: .adaptive(lightHex: 0x0F0F0F, darkHex: 0xF5F5F5)
            ),
            GoatVectorLayer(
                d: "M517.36 400H634.72V634.72H517.36Z",
                brandFill: .adaptive(lightHex: 0x0F0F0F, darkHex: 0xF5F5F5)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (museIcon)
    static let muse = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 287.56, height: 191),
        layers: [
            GoatVectorLayer(
                d: "m31.06,125.96c0,10.98 2.41,19.41 5.56,24.51 4.13,6.68 10.29,9.51 16.57,9.51 8.1,0 15.51-2.01 29.79-21.76 11.44-15.83 24.92-38.05 33.99-51.98l15.36-23.6c10.67-16.39 23.02-34.61 37.18-46.96 11.56-10.08 24.03-15.68 36.58-15.68 21.07,0 41.14,12.21 56.5,35.11 16.81,25.08 24.97,56.67 24.97,89.27 0,19.38-3.82,33.62-10.32,44.87-6.28,10.88-18.52,21.75-39.11,21.75l0-31.02c17.63,0 22.03-16.2 22.03-34.74 0-26.42-6.16-55.74-19.73-76.69-9.63-14.86-22.11-23.94-35.84-23.94-14.85,0-26.8,11.2-40.23,31.17-7.14,10.61-14.47,23.54-22.7,38.13l-9.06,16.05c-18.2,32.27-22.81,39.62-31.91,51.75-15.95,21.24-29.57,29.29-47.5,29.29-21.27,0-34.72-9.21-43.05-23.09-6.8-11.31-10.14-26.15-10.14-43.06z",
                brandFill: .fixed(hex: 0x0081FB)
            ),
            GoatVectorLayer(
                d: "m24.49,37.3c14.24-21.95 34.79-37.3 58.36-37.3 13.65,0 27.22,4.04 41.39,15.61 15.5,12.65 32.02,33.48 52.63,67.81l7.39,12.32c17.84,29.72 27.99,45.01 33.93,52.22 7.64,9.26 12.99,12.02 19.94,12.02 17.63,0 22.03-16.2 22.03-34.74l27.4-.86c0,19.38-3.82,33.62-10.32,44.87-6.28,10.88-18.52,21.75-39.11,21.75-12.8,0-24.14-2.78-36.68-14.61-9.64-9.08-20.91-25.21-29.58-39.71l-25.79-43.08c-12.94-21.62-24.81-37.74-31.68-45.04-7.39-7.85-16.89-17.33-32.05-17.33-12.27,0-22.69,8.61-31.41,21.78z",
                brandFill: .linearGradient(
                    start: CGPoint(x: 61, y: 117),
                    end: CGPoint(x: 259, y: 127),
                    stops: [
                        GoatVectorGradientStop(location: 0.0, hex: 0x0064E1),
                        GoatVectorGradientStop(location: 0.4, hex: 0x0064E1),
                        GoatVectorGradientStop(location: 0.83, hex: 0x0073EE),
                        GoatVectorGradientStop(location: 1.0, hex: 0x0082FB),
                    ]
                )
            ),
            GoatVectorLayer(
                d: "m82.35,31.23c-12.27,0-22.69,8.61-31.41,21.78-12.33,18.61-19.88,46.33-19.88,72.95 0,10.98 2.41,19.41 5.56,24.51l-26.48,17.44c-6.8-11.31-10.14-26.15-10.14-43.06 0-30.75 8.44-62.8 24.49-87.55 14.24-21.95 34.79-37.3 58.36-37.3z",
                brandFill: .linearGradient(
                    start: CGPoint(x: 45, y: 139),
                    end: CGPoint(x: 45, y: 66),
                    stops: [
                        GoatVectorGradientStop(location: 0.0, hex: 0x0082FB),
                        GoatVectorGradientStop(location: 1.0, hex: 0x0064E0),
                    ]
                )
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (fxIcon)
    static let fx = GoatSVGVectorAsset(
        viewBox: CGRect(x: 166.241, y: 0, width: 155.861, height: 156),
        layers: [
            GoatVectorLayer(
                d: "M237.89 0C243.18 0 249.38 1.42 253.03 3.07L255.09 4.01L250.08 18.63L247.68 17.75C244.9 16.72 241.94 15.8 238.49 15.8C234.98 15.8 232.79 16.56 231.08 18.32C229.23 20.23 227.63 23.64 226.23 29.76L226.23 29.76L226.23 29.76L225.14 34.85H241.67L260.43 34.95L260.69 34.95L260.84 35.17L278.85 61.63L296.74 34.95H320.87L291.68 76.74L322.1 119.75H299.33L299.18 119.55L241.14 40.48L239.35 49.4H222.07L205.69 127.21C203.93 135.71 201.19 142.84 196.78 147.87C192.27 153.01 186.2 155.75 178.34 155.75C174.18 155.75 170.75 155.11 167.91 154.11L166.24 153.52V137.18L166.9 137.4L169.53 138.28C172.18 139.16 174.41 139.8 177.14 139.8C178.53 139.8 179.7 139.53 180.73 138.98C181.76 138.43 182.68 137.6 183.52 136.44C185.3 133.99 186.72 130.13 187.9 124.67L203.76 49.4H189.87L191.76 39.44L192.04 39.35L206.82 34.47L208.15 28.64C210.52 18.21 213.77 10.94 218.71 6.32C223.74 1.61 230.13 0 237.89 0ZM273.99 99.08L260.07 120.25H234.54L261 82.02L273.99 99.08Z",
                brandFill: .adaptive(lightHex: 0x0F0F0F, darkHex: 0xF5F5F5)
            ),
        ]
    )

    // Ground truth: packages/goat2-client/src/provider-meta/clients.ts (acpRegistryClient)
    static let acp = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 576, height: 220),
        layers: [
            GoatVectorLayer(
                d: "M568.003 115.821L517.278 27.9661C507.183 10.4816 489.084 0.0227367 468.894 0.0227367C448.727 0.0227367 430.674 10.4361 420.556 27.8752L343.251 161.749H242.755C236.23 161.749 230.386 158.384 227.135 152.745C223.861 147.106 223.861 140.376 227.135 134.715L277.861 46.8603C281.112 41.2216 286.955 37.8338 293.481 37.8338C300.006 37.8338 305.827 41.1988 309.101 46.8603L312.125 52.0897C313.353 54.2042 315.604 55.5002 318.036 55.5002C320.469 55.5002 322.743 54.1815 323.948 52.067L337.385 28.5118C338.795 26.0335 338.522 22.9413 336.703 20.7586C325.699 7.57131 309.874 0 293.322 0C292.662 0 292.003 0 291.321 0.0454733C272.04 0.75031 254.76 11.1864 245.074 27.9434L200.215 105.657L155.81 29.1484C145.465 11.2092 126.594 0.0227367 106.608 0.0227367C105.949 0.0227367 105.289 0.0227367 104.607 0.06821C85.3265 0.773047 68.0467 11.2092 58.3608 27.9661L7.65806 115.821C-6.25678 139.899 -0.868187 168.82 21.05 187.759C29.8945 195.422 41.6039 199.628 54.0181 199.628H148.648C151.081 199.628 153.332 198.332 154.56 196.217L168.52 172.026C169.748 169.911 169.748 167.319 168.52 165.205C167.292 163.09 165.041 161.794 162.608 161.794H56.0417C49.5163 161.794 43.6729 158.429 40.4216 152.79C37.1475 147.152 37.1475 140.422 40.4216 134.76L91.1471 46.9057C94.3985 41.2671 100.242 37.8793 106.767 37.8793C113.293 37.8793 119.113 41.2443 122.387 46.9057L194.826 172.526C195.031 172.89 195.258 173.208 195.531 173.526C198.76 178.665 202.83 183.485 207.786 187.782C216.631 195.444 228.34 199.651 240.754 199.651H321.424L315.581 209.769C314.353 211.883 314.353 214.475 315.581 216.59C316.809 218.704 319.059 220 321.492 220H349.436C351.868 220 354.119 218.704 355.347 216.59L364.396 200.901L367.17 196.468C367.17 196.468 367.261 196.331 367.284 196.263L453.274 46.9285C456.525 41.2898 462.369 37.902 468.894 37.902C475.42 37.902 481.263 41.2671 484.514 46.9285L535.24 134.783C538.491 140.422 538.514 147.174 535.24 152.813C531.988 158.452 526.145 161.84 519.62 161.84H418.669C416.236 161.84 413.985 163.136 412.757 165.25L398.774 189.442C397.546 191.556 397.546 194.148 398.774 196.263C400.002 198.377 402.253 199.673 404.686 199.673H518.21C539.81 199.673 559.295 188.237 569.026 169.843C578.053 152.79 577.666 132.623 567.981 115.843L568.003 115.821Z",
                brandFill: .adaptive(lightHex: 0x000000, darkHex: 0xFFFFFF)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (omoIcon)
    static let omo = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
        layers: [
            GoatVectorLayer(
                d: "M2 12a5 5 0 1 1 10 0 5 5 0 0 1-10 0Zm10 0a5 5 0 1 1 10 0 5 5 0 0 1-10 0ZM7 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Zm10 0a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z",
                fillRuleEvenOdd: true,
                brandFill: .adaptive(lightHex: 0x0F0F0F, darkHex: 0xF5F5F5)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (mhcIcon)
    static let mhc = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
        layers: [
            GoatVectorLayer(
                d: "M3 20V9.5a4.5 4.5 0 0 1 9 0V20h-2V9.5a2.5 2.5 0 0 0-5 0V20Zm9 0V9.5a4.5 4.5 0 0 1 9 0V20h-2V9.5a2.5 2.5 0 0 0-5 0V20Z",
                brandFill: .adaptive(lightHex: 0x0F0F0F, darkHex: 0xF5F5F5)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (devinCloudIcon)
    static let devin = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
        layers: [
            GoatVectorLayer(
                d: "M2.033 9.867l2.554 1.483a.589.589 0 00.592 0l2.554-1.483.01-.008a.608.608 0 00.11-.084l.013-.015a.631.631 0 00.076-.1c.003-.005.008-.01.01-.016a.558.558 0 00.052-.125l.007-.028a.611.611 0 00.019-.14V7.868c0-.572.307-1.105.8-1.392a1.595 1.595 0 011.598 0l1.277.742a.54.54 0 00.129.053l.028.01c.044.01.088.015.133.016h.006l.013-.002a.587.587 0 00.27-.074l.011-.004 2.554-1.483a.596.596 0 00.297-.516V2.253a.595.595 0 00-.297-.516L12.293.257a.587.587 0 00-.591 0L9.148 1.737l-.01.01a.609.609 0 00-.109.083l-.014.015a.632.632 0 00-.076.1c-.003.005-.008.01-.01.016a.57.57 0 00-.052.124l-.007.028a.612.612 0 00-.018.14v1.483c0 .572-.307 1.105-.8 1.393a1.597 1.597 0 01-1.599 0l-1.276-.742a.603.603 0 00-.13-.053l-.028-.008a.658.658 0 00-.133-.018h-.02a.57.57 0 00-.269.074c-.003.002-.008.002-.012.005L2.033 5.872a.596.596 0 00-.297.515v2.966c0 .213.113.41.297.515z",
                brandFill: .fixed(hex: 0x3969CA)
            ),
            GoatVectorLayer(
                d: "M15.943 10.607a1.596 1.596 0 011.599 0l1.276.74c.041.025.085.04.13.055l.028.008c.043.01.088.016.133.018h.005c.005 0 .01-.002.014-.003a.474.474 0 00.122-.016l.021-.005a.616.616 0 00.126-.052c.004-.002.009-.002.013-.005l2.554-1.482a.597.597 0 00.297-.516V6.383a.596.596 0 00-.297-.515l-2.552-1.483a.587.587 0 00-.592 0l-2.553 1.482-.011.008a.61.61 0 00-.108.084l-.014.016a.637.637 0 00-.076.1c-.003.005-.008.01-.01.016a.57.57 0 00-.052.124l-.007.029a.612.612 0 00-.018.14v1.482c0 .572-.307 1.105-.8 1.393a1.597 1.597 0 01-1.599 0l-1.276-.742a.584.584 0 00-.13-.053l-.028-.008a.62.62 0 00-.133-.018h-.02a.587.587 0 00-.269.074l-.012.004L9.15 10a.596.596 0 00-.296.516v2.966c0 .212.112.409.296.515l2.554 1.483s.008.002.012.005c.04.022.082.04.126.052l.02.004a.57.57 0 00.123.017l.014.002h.006c.054 0 .108-.01.16-.025a.587.587 0 00.13-.054l1.277-.741a1.597 1.597 0 012.398 1.392v1.482c0 .049.007.095.019.14l.007.028a.619.619 0 00.051.125c.004.006.008.01.01.016a.6.6 0 00.076.1l.014.015c.033.032.069.06.108.084.004.002.006.006.011.008l2.554 1.483a.59.59 0 00.593 0l2.554-1.483a.597.597 0 00.296-.516v-2.965a.595.595 0 00-.296-.516l-2.554-1.483s-.008-.002-.012-.005a.54.54 0 00-.126-.051c-.007-.003-.013-.003-.02-.005a.635.635 0 00-.125-.017h-.018a.557.557 0 00-.16.026.588.588 0 00-.13.053l-1.276.742a1.595 1.595 0 01-1.598 0 1.615 1.615 0 010-2.785l-.005-.001z",
                brandFill: .fixed(hex: 0x21C19A)
            ),
            GoatVectorLayer(
                d: "M14.848 18.265l-2.554-1.482-.012-.005a.526.526 0 00-.126-.052c-.007-.002-.014-.002-.02-.005a.64.64 0 00-.124-.017h-.02a.56.56 0 00-.16.026.588.588 0 00-.13.053l-1.276.742a1.594 1.594 0 01-1.598 0c-.493-.286-.8-.82-.8-1.393V14.65a.563.563 0 00-.018-.14l-.008-.028a.604.604 0 00-.051-.124l-.01-.017a.603.603 0 00-.076-.1l-.014-.015a.596.596 0 00-.109-.084c-.003-.002-.005-.006-.01-.008L5.178 12.65a.587.587 0 00-.591 0l-2.554 1.483a.596.596 0 00-.297.516v2.965c0 .213.113.41.297.516l2.554 1.483.012.004a.618.618 0 00.267.074l.016.002h.007a.55.55 0 00.16-.026.584.584 0 00.129-.053l1.277-.742a1.597 1.597 0 012.398 1.393v1.482c0 .05.007.095.019.14l.007.028c.013.044.03.085.051.125l.01.016c.022.036.047.07.076.1l.014.015c.032.032.069.06.109.084l.01.008 2.554 1.483a.587.587 0 00.593 0l2.554-1.483a.596.596 0 00.296-.515v-2.966a.596.596 0 00-.296-.516h-.002z",
                brandFill: .fixed(hex: 0x0294DE)
            ),
        ]
    )

    // Ground truth: packages/provider-icons/src/providerIconDefs.ts (asideIcon)
    static let aside = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 138, height: 138),
        layers: [
            GoatVectorLayer(
                d: "M130.068 36.9098C129.013 34.8966 127.853 32.9487 126.608 31.061C124.299 27.5618 121.678 24.2886 118.786 21.2713C118.465 20.9098 118.134 20.5534 117.792 20.212C117.441 19.8606 117.074 19.5192 116.703 19.1929C111.923 14.9808 105.552 12.8471 98.0464 12.8471C95.6115 12.8471 93.056 13.073 90.4001 13.5249C87.94 13.9416 85.3846 14.5591 82.7488 15.3724C71.5379 18.8314 59.835 25.6139 49.0558 34.8012C48.4182 35.3434 47.7856 35.8957 47.1531 36.4579C46.5255 37.0152 45.8979 37.5775 45.2804 38.1498C44.6779 37.5976 44.0654 37.0303 43.4378 36.4379C42.8404 35.8756 42.2329 35.2982 41.6104 34.7058C38.9394 32.1505 36.0426 29.2989 32.8897 26.1461L26.142 32.8885C29.3 36.0463 32.1516 38.938 34.7071 41.6139C35.2995 42.2314 35.8769 42.8388 36.4342 43.4363C37.0266 44.0638 37.5989 44.6763 38.1512 45.2787C37.5789 45.8962 37.0115 46.5238 36.4543 47.1513C35.8919 47.7839 35.3447 48.4165 34.8025 49.0541C25.6149 59.8328 18.8321 71.5403 15.3679 82.7508C14.5546 85.3764 13.9421 87.9318 13.5204 90.3918C12.9279 88.8706 12.4008 87.3143 11.9389 85.7329C11.4619 84.1214 11.0553 82.4797 10.7189 80.8129C9.94572 76.9975 9.53905 73.0464 9.53905 69C9.53905 56.1278 13.6459 44.2044 20.6194 34.4649C24.4451 29.1232 29.1242 24.4442 34.4661 20.6237C44.206 13.6454 56.1298 9.53871 68.9975 9.53871C73.0441 9.53871 76.9952 9.94536 80.8109 10.7185C80.9615 10.6683 81.1171 10.6181 81.2677 10.5729C84.2198 9.6592 87.1066 8.97643 89.9081 8.51455C92.7146 8.0577 95.4307 7.82676 98.0464 7.82676C99.0857 7.82676 100.11 7.8619 101.114 7.93721C91.5147 2.87165 80.5849 0 68.9975 0C30.9517 0 0 30.9556 0 69C0 80.582 2.86674 91.5013 7.93248 101.095C8.98679 103.103 10.1465 105.056 11.3916 106.939C13.7011 110.438 16.3218 113.711 19.2137 116.729C19.535 117.09 19.8663 117.447 20.2077 117.788C20.5642 118.144 20.9307 118.491 21.3123 118.822C26.0918 123.024 32.4579 125.153 39.9536 125.153C42.3885 125.153 44.939 124.927 47.5999 124.475C50.065 124.058 52.6204 123.441 55.2512 122.628C62.1695 120.489 69.2786 117.09 76.2371 112.637C80.5548 109.876 84.8173 106.713 88.9442 103.194C86.2582 100.734 83.8282 98.6353 81.6141 96.9032C72.1504 104.765 62.044 110.544 52.4347 113.516C47.9563 114.896 43.7843 115.584 40.064 115.584C38.8189 115.584 37.6291 115.509 36.4944 115.348C35.4652 115.218 34.4812 115.017 33.5474 114.751C32.8495 114.555 32.1818 114.324 31.5441 114.058C30.0731 113.445 28.7678 112.652 27.6432 111.683C27.1913 111.246 26.7495 110.81 26.3177 110.358C25.3438 109.233 24.5555 107.928 23.948 106.462C23.6769 105.824 23.446 105.152 23.2502 104.449C22.9841 103.515 22.7833 102.531 22.6477 101.502C22.0352 96.9735 22.6377 91.5364 24.4852 85.5622C27.4524 75.9532 33.2311 65.8472 41.0932 56.3838C41.6355 55.7312 42.1877 55.0835 42.75 54.4359C43.3023 53.7933 43.8696 53.1607 44.442 52.5282C45.7122 51.1275 47.0275 49.7519 48.3881 48.3914C49.7487 47.0308 51.1243 45.7155 52.5251 44.4454C53.1576 43.873 53.7952 43.3057 54.4379 42.7535C55.0855 42.1862 55.7332 41.6339 56.3859 41.0917C65.8496 33.2349 75.956 27.4564 85.5653 24.4844C90.0437 23.1038 94.2157 22.416 97.936 22.416C99.1811 22.416 100.371 22.4913 101.506 22.6519C102.54 22.7824 103.524 22.9833 104.458 23.2493C105.156 23.4451 105.818 23.6761 106.456 23.9422C107.922 24.5496 109.227 25.3428 110.352 26.3118C110.804 26.7485 111.245 27.1903 111.682 27.6422C112.651 28.7617 113.444 30.067 114.047 31.5279C114.323 32.1705 114.554 32.8433 114.75 33.5461C115.016 34.4799 115.217 35.4639 115.352 36.4931C115.965 41.0215 115.362 46.4585 113.515 52.4328C110.548 62.0418 104.769 72.1528 96.9068 81.6162C96.3645 82.2688 95.8123 82.9165 95.25 83.5591C94.6977 84.2017 94.1304 84.8343 93.553 85.4668C93.0008 84.784 92.4836 84.1113 91.9916 83.4587C91.4544 82.7458 90.9574 82.0479 90.4905 81.3702C87.2422 76.636 85.7009 72.7201 85.7009 69C85.7009 60.7967 93.1865 51.6747 109.905 34.8464C109.398 33.0692 108.59 31.5982 107.495 30.5038C106.3 29.3089 104.759 28.5559 103.152 28.099C86.3234 44.8169 77.2061 52.3022 69.0025 52.3022C65.2773 52.3022 61.3662 50.761 56.6319 47.5128C55.0454 48.9235 53.479 50.4045 51.9427 51.9408C50.4064 53.477 48.9253 55.0434 47.5095 56.6348C50.7578 61.364 52.2991 65.2799 52.2991 69C52.2991 77.2033 44.8135 86.3253 28.095 103.149C28.6021 104.926 29.4054 106.397 30.5049 107.496C31.7048 108.691 33.2411 109.444 34.8477 109.901C51.6766 93.1831 60.7939 85.6978 69.0025 85.6978C72.7227 85.6978 76.6338 87.239 81.3681 90.4872C82.0459 90.9491 82.7438 91.4511 83.4617 91.9883C84.1144 92.4803 84.7871 93.0024 85.475 93.5546C87.694 95.3319 90.0939 97.4203 92.7196 99.8452C93.3221 100.397 93.9396 100.97 94.5672 101.562C95.1646 102.124 95.7721 102.702 96.3896 103.294C99.0656 105.85 101.957 108.696 105.11 111.854L111.858 105.107C108.705 101.954 105.853 99.062 103.298 96.3861C102.705 95.7686 102.128 95.1612 101.566 94.5637C100.978 93.9362 100.401 93.3187 99.8488 92.7162C100.421 92.0937 100.988 91.4762 101.541 90.8487C102.103 90.2161 102.655 89.5785 103.203 88.9409C112.39 78.1622 119.168 66.4547 122.632 55.2492C123.445 52.6185 124.058 50.0632 124.475 47.5981C125.067 49.1243 125.599 50.6807 126.061 52.2671C126.538 53.8786 126.945 55.5203 127.281 57.1871C128.054 61.0025 128.461 64.9536 128.461 69C128.461 81.8672 124.354 93.7906 117.381 103.53C113.56 108.872 108.876 113.556 103.534 117.376C93.794 124.355 81.8702 128.461 68.9975 128.461C64.9559 128.461 61.0048 128.055 57.1891 127.281C57.0385 127.332 56.8829 127.382 56.7323 127.427C50.8281 129.249 45.185 130.173 39.9536 130.173C38.9143 130.173 37.8901 130.138 36.886 130.063C46.4853 135.128 57.41 138 68.9975 138C107.048 138 138 107.044 138 69C138 57.423 135.133 46.5037 130.068 36.9098Z",
                brandFill: .monochromeInk
            ),
        ]
    )

    // Ground truth: apps/web/src/components/chat/ProviderInstanceIcon.tsx (CpuSvgGlyph)
    // Exact hollow stroked 1.75px rounded rect + 8 verbatim pin strokes (zero filled approximation).
    static let generic: GoatSVGVectorAsset = {
        let stroke = GoatVectorStrokeStyle(lineWidth: 1.75, lineCap: .round, lineJoin: .round)
        return GoatSVGVectorAsset(
            viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
            layers: [
                GoatVectorLayer(
                    parsedPath: GoatSVGPathParser.rect(x: 6, y: 6, width: 12, height: 12, rx: 2),
                    brandFill: .none,
                    stroke: stroke,
                    brandStroke: .monochromeInk
                ),
                GoatVectorLayer(
                    d: "M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4",
                    brandFill: .none,
                    stroke: stroke,
                    brandStroke: .monochromeInk
                ),
            ]
        )
    }()

    static func asset(for kind: GoatProviderKind) -> GoatSVGVectorAsset {
        switch kind {
        case .codex: return codex
        case .claude: return claude
        case .grok: return grok
        case .antigravity: return antigravity
        case .gemini: return gemini
        case .opencode: return opencode
        case .pi: return pi
        case .muse: return muse
        case .fx: return fx
        case .acp: return acp
        case .omo: return omo
        case .mhc: return mhc
        case .devin: return devin
        case .aside: return aside
        case .generic: return generic
        }
    }
}

private enum GoatChannelVectorCatalog {
    // Ground truth: apps/mobile/src/features/goat-bot/MobileBotSvgChips.tsx (SLACK_MARK)
    static let slack = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 122.8, height: 122.8),
        layers: [
            GoatVectorLayer(
                d: "M25.8 77.6c0 7.1-5.8 12.9-12.9 12.9S0 84.7 0 77.6s5.8-12.9 12.9-12.9h12.9v12.9zm6.5 0c0-7.1 5.8-12.9 12.9-12.9s12.9 5.8 12.9 12.9v32.3c0 7.1-5.8 12.9-12.9 12.9s-12.9-5.8-12.9-12.9V77.6z",
                brandFill: .fixed(hex: 0xE01E5A)
            ),
            GoatVectorLayer(
                d: "M45.2 25.8c-7.1 0-12.9-5.8-12.9-12.9S38.1 0 45.2 0s12.9 5.8 12.9 12.9v12.9H45.2zm0 6.5c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9H12.9C5.8 58.1 0 52.3 0 45.2s5.8-12.9 12.9-12.9h32.3z",
                brandFill: .fixed(hex: 0x36C5F0)
            ),
            GoatVectorLayer(
                d: "M97 45.2c0-7.1 5.8-12.9 12.9-12.9s12.9 5.8 12.9 12.9-5.8 12.9-12.9 12.9H97V45.2zm-6.5 0c0 7.1-5.8 12.9-12.9 12.9s-12.9-5.8-12.9-12.9V12.9C64.7 5.8 70.5 0 77.6 0s12.9 5.8 12.9 12.9v32.3z",
                brandFill: .fixed(hex: 0x2EB67D)
            ),
            GoatVectorLayer(
                d: "M77.6 97c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9-12.9-5.8-12.9-12.9V97h12.9zm0-6.5c-7.1 0-12.9-5.8-12.9-12.9s5.8-12.9 12.9-12.9h32.3c7.1 0 12.9 5.8 12.9 12.9s-5.8 12.9-12.9 12.9H77.6z",
                brandFill: .fixed(hex: 0xECB22E)
            ),
        ]
    )

    // Ground truth: apps/mobile/src/features/goat-bot/MobileBotSvgChips.tsx (MobileDiscordLogo)
    static let discord = GoatSVGVectorAsset(
        viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
        layers: [
            GoatVectorLayer(
                d: "M20.317 4.37a19.791 19.791 0 0 0-4.885-1.515.074.074 0 0 0-.079.037c-.21.375-.444.864-.608 1.25a18.27 18.27 0 0 0-5.487 0 12.64 12.64 0 0 0-.617-1.25.077.077 0 0 0-.079-.037A19.736 19.736 0 0 0 3.677 4.37a.07.07 0 0 0-.032.027C.533 9.046-.32 13.58.099 18.057a.082.082 0 0 0 .031.057 19.9 19.9 0 0 0 5.993 3.03.078.078 0 0 0 .084-.028c.462-.63.874-1.295 1.226-1.994a.076.076 0 0 0-.041-.106 13.107 13.107 0 0 1-1.872-.892.077.077 0 0 1-.008-.128 10.2 10.2 0 0 0 .372-.292.074.074 0 0 1 .077-.01c3.928 1.793 8.18 1.793 12.061 0a.074.074 0 0 1 .078.01c.12.098.246.198.373.292a.077.077 0 0 1-.006.127 12.299 12.299 0 0 1-1.873.892.077.077 0 0 0-.041.107c.36.698.772 1.362 1.225 1.993a.076.076 0 0 0 .084.028 19.839 19.839 0 0 0 6.002-3.03.077.077 0 0 0 .032-.054c.5-5.177-.838-9.674-3.549-13.66a.061.061 0 0 0-.031-.028zM8.02 15.33c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.956-2.419 2.157-2.419 1.21 0 2.176 1.096 2.157 2.42 0 1.333-.956 2.418-2.157 2.418zm7.975 0c-1.183 0-2.157-1.085-2.157-2.419 0-1.333.955-2.419 2.157-2.419 1.21 0 2.176 1.096 2.157 2.42 0 1.333-.946 2.418-2.157 2.418z",
                fillRuleEvenOdd: true,
                brandFill: .fixed(hex: 0x5865F2)
            ),
        ]
    )

    // Ground truth: apps/mobile/src/features/goat-bot/MobileBotSvgChips.tsx (MobileTelegramLogo)
    static let telegram: GoatSVGVectorAsset = {
        let circle = "M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20z"
        let plane = "M16.95 7.56a.75.75 0 0 1 .98.84l-1.56 7.52a.75.75 0 0 1-1.18.45l-2.34-1.73-1.2 1.15a.5.5 0 0 1-.85-.34v-2.17l4.66-4.23c.16-.14-.04-.35-.21-.23l-5.76 3.63-2.25-.7c-.49-.16-.5-.86-.01-1.04l9.72-3.15z"
        return GoatSVGVectorAsset(
            viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
            layers: [
                GoatVectorLayer(d: circle, brandFill: .fixed(hex: 0x26A5E4)),
                GoatVectorLayer(d: plane, brandFill: .fixed(hex: 0xFFFFFF)),
            ],
            monochromeCutout: GoatSVGPathParser.parse(circle + " " + plane)
        )
    }()

    static func asset(for kind: GoatChannelKind) -> GoatSVGVectorAsset {
        switch kind {
        case .slack: return slack
        case .discord: return discord
        case .telegram: return telegram
        }
    }
}

// MARK: - Canonical MobileBotSvgChips Monochrome 24x24 Stroke Glyphs

/// All 23 monochrome 24x24 `strokeWidth=1.75` glyphs ported verbatim from
/// `apps/mobile/src/features/goat-bot/MobileBotSvgChips.tsx` (`ICON_PATHS`).
public enum GoatBotChipIconKind: String, CaseIterable, Sendable, Equatable, Hashable {
    case laptop
    case server
    case cpu
    case clock
    case pencil
    case code
    case `repeat`
    case sliders
    case message
    case briefcase
    case book
    case image
    case video
    case fileCode = "file-code"
    case fileText = "file-text"
    case archive
    case file
    case alertCircle = "alert-circle"
    case wifiOff = "wifi-off"
    case refresh
    case checkCircle = "check-circle"
    case pin
    case layers

    public var displayName: String { rawValue }

    public static func resolve(_ raw: String?) -> GoatBotChipIconKind? {
        guard let raw else { return nil }
        let normalized = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return GoatBotChipIconKind(rawValue: normalized)
    }

    public var vectorAsset: GoatSVGVectorAsset {
        GoatBotChipVectorCatalog.asset(for: self)
    }
}

/// Pure SwiftUI `Shape` for any `GoatBotChipIconKind` (`MobileBotSvgChips.tsx`).
public struct GoatBotChipGlyphShape: Shape {
    public let kind: GoatBotChipIconKind

    public init(kind: GoatBotChipIconKind) {
        self.kind = kind
    }

    public func path(in rect: CGRect) -> Path {
        kind.vectorAsset.combinedMonochromePath(in: rect)
    }
}

/// Renders any of the 23 verbatim `MobileBotSvgChips.tsx` 24x24 `strokeWidth=1.75` glyphs.
public struct GoatBotChipGlyph: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public let kind: GoatBotChipIconKind
    public let size: CGFloat
    public let renderingMode: GoatGlyphRenderingMode
    public let isDecorative: Bool
    private let explicitAccessibilityLabel: String?

    public init(
        kind: GoatBotChipIconKind,
        size: CGFloat = 15,
        renderingMode: GoatGlyphRenderingMode = .monochrome,
        decorative: Bool = true,
        accessibilityLabel: String? = nil
    ) {
        self.kind = kind
        self.size = size
        self.renderingMode = renderingMode
        self.isDecorative = decorative
        self.explicitAccessibilityLabel = accessibilityLabel
    }

    public var resolvedAccessibilityLabel: String {
        explicitAccessibilityLabel ?? kind.displayName
    }

    public var body: some View {
        let base = GoatVectorAssetView(
            asset: kind.vectorAsset,
            size: size,
            renderingMode: renderingMode,
            palette: palette,
            colorScheme: colorScheme
        )
        if isDecorative {
            base.accessibilityHidden(true)
        } else {
            base
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(resolvedAccessibilityLabel)
                .accessibilityAddTraits(.isImage)
        }
    }
}

private enum GoatBotChipVectorCatalog {
    private static let chipStroke = GoatVectorStrokeStyle(lineWidth: 1.75, lineCap: .round, lineJoin: .round)

    private static func strokeAsset(_ paths: [String]) -> GoatSVGVectorAsset {
        GoatSVGVectorAsset(
            viewBox: CGRect(x: 0, y: 0, width: 24, height: 24),
            layers: paths.map { d in
                GoatVectorLayer(d: d, brandFill: .none, stroke: chipStroke, brandStroke: .monochromeInk)
            }
        )
    }

    // Ground truth: apps/mobile/src/features/goat-bot/MobileBotSvgChips.tsx (ICON_PATHS)
    static let laptop = strokeAsset(["M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v9H4V6z", "M2 18h20"])
    static let server = strokeAsset([
        "M4 5a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5z",
        "M4 15a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-4z",
        "M8 7h.01",
        "M8 17h.01",
    ])
    static let cpu = strokeAsset([
        "M7 7h10v10H7z",
        "M10 10h4v4h-4z",
        "M9 3v4",
        "M15 3v4",
        "M9 17v4",
        "M15 17v4",
        "M3 9h4",
        "M3 15h4",
        "M17 9h4",
        "M17 15h4",
    ])
    static let clock = strokeAsset(["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 7v5l3 2"])
    static let pencil = strokeAsset(["M4 20h4l10.5-10.5a2.1 2.1 0 0 0-3-3L5 17v3z", "M13.5 6.5l4 4"])
    static let code = strokeAsset(["M8 8l-4 4 4 4", "M16 8l4 4-4 4", "M14 5l-4 14"])
    static let `repeat` = strokeAsset([
        "M17 2l4 4-4 4",
        "M3 11V9a3 3 0 0 1 3-3h15",
        "M7 22l-4-4 4-4",
        "M21 13v2a3 3 0 0 1-3 3H3",
    ])
    static let sliders = strokeAsset(["M4 6h16", "M4 12h16", "M4 18h16", "M8 4v4", "M16 10v4", "M11 16v4"])
    static let message = strokeAsset(["M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H9l-5 4V6z"])
    static let briefcase = strokeAsset([
        "M4 9a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V9z",
        "M9 7V5a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2",
    ])
    static let book = strokeAsset(["M4 5a2 2 0 0 1 2-2h12v16H6a2 2 0 0 0-2 2V5z", "M6 19h12", "M8 7h6"])
    static let image = strokeAsset([
        "M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6z",
        "M9 9.5a1 1 0 1 0 0 .01",
        "M5 17l4.5-4.5a1.5 1.5 0 0 1 2.1 0L16 17",
        "M14 15l1.5-1.5a1.5 1.5 0 0 1 2.1 0L19 15",
    ])
    static let video = strokeAsset([
        "M3 7a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z",
        "M16 10l5-3v10l-5-3v-4z",
    ])
    static let fileCode = strokeAsset([
        "M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
        "M14 3v5h5",
        "M10 13l-2 2 2 2",
        "M14 13l2 2-2 2",
    ])
    static let fileText = strokeAsset([
        "M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z",
        "M14 3v5h5",
        "M8 13h8",
        "M8 17h5",
    ])
    static let archive = strokeAsset(["M4 5h16v4H4V5z", "M6 9v10a2 2 0 0 0 2 2h8a2 2 0 0 0 2-2V9", "M10 13h4"])
    static let file = strokeAsset(["M6 3h8l5 5v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z", "M14 3v5h5"])
    static let alertCircle = strokeAsset(["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M12 8v5", "M12 16h.01"])
    static let wifiOff = strokeAsset([
        "M3 3l18 18",
        "M8.5 16.5a5 5 0 0 1 7 0",
        "M5 13a10 10 0 0 1 5.2-2.6",
        "M15.8 10.9A10 10 0 0 1 19 13",
        "M12 19h.01",
    ])
    static let refresh = strokeAsset([
        "M20 11a8 8 0 0 0-14.5-4.6L4 8",
        "M4 4v4h4",
        "M4 13a8 8 0 0 0 14.5 4.6L20 16",
        "M20 20v-4h-4",
    ])
    static let checkCircle = strokeAsset(["M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z", "M8.5 12.5l2.3 2.3 4.7-5.1"])
    static let pin = strokeAsset([
        "M14 4l6 6-2 2-3-1-4 4 1 3-2 2-3.5-3.5L3 20l3.5-3.5L3 13l2-2 3 1 4-4-1-3 2-2z",
    ])
    static let layers = strokeAsset(["M12 4l8 4-8 4-8-4 8-4z", "M4 12l8 4 8-4", "M4 16l8 4 8-4"])

    static func asset(for kind: GoatBotChipIconKind) -> GoatSVGVectorAsset {
        switch kind {
        case .laptop: return laptop
        case .server: return server
        case .cpu: return cpu
        case .clock: return clock
        case .pencil: return pencil
        case .code: return code
        case .repeat: return `repeat`
        case .sliders: return sliders
        case .message: return message
        case .briefcase: return briefcase
        case .book: return book
        case .image: return image
        case .video: return video
        case .fileCode: return fileCode
        case .fileText: return fileText
        case .archive: return archive
        case .file: return file
        case .alertCircle: return alertCircle
        case .wifiOff: return wifiOff
        case .refresh: return refresh
        case .checkCircle: return checkCircle
        case .pin: return pin
        case .layers: return layers
        }
    }
}
