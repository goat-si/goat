import SwiftUI

/// Absolute SVG path parser for M, C, L, Q and Z.
/// Body paths are generated from packages/bot-face/src/shapes.ts.
enum BotFacePath {
    static func shape(from svg: String) -> Path {
        var path = Path()
        var index = svg.startIndex
        var command: Character = "M"
        var started = false

        func skipSeparators() {
            while index < svg.endIndex {
                let character = svg[index]
                if character.isWhitespace || character == "," {
                    index = svg.index(after: index)
                } else {
                    break
                }
            }
        }

        func readNumber() -> CGFloat? {
            skipSeparators()
            guard index < svg.endIndex else { return nil }
            let start = index
            if svg[index] == "+" || svg[index] == "-" {
                index = svg.index(after: index)
            }
            var sawDigit = false
            var sawDot = false
            while index < svg.endIndex {
                let character = svg[index]
                if character.isNumber {
                    sawDigit = true
                    index = svg.index(after: index)
                } else if character == ".", !sawDot {
                    sawDot = true
                    index = svg.index(after: index)
                } else {
                    break
                }
            }
            guard sawDigit, let value = Double(svg[start..<index]) else { return nil }
            return CGFloat(value)
        }

        while index < svg.endIndex {
            skipSeparators()
            guard index < svg.endIndex else { break }
            if svg[index].isLetter {
                command = svg[index]
                index = svg.index(after: index)
            } else if !started {
                break
            }
            switch command {
            case "M":
                guard let x = readNumber(), let y = readNumber() else { return path }
                path.move(to: CGPoint(x: x, y: y))
                started = true
                command = "L"
            case "L":
                guard let x = readNumber(), let y = readNumber() else { return path }
                path.addLine(to: CGPoint(x: x, y: y))
            case "C":
                guard let x1 = readNumber(), let y1 = readNumber(),
                      let x2 = readNumber(), let y2 = readNumber(),
                      let x = readNumber(), let y = readNumber()
                else { return path }
                path.addCurve(
                    to: CGPoint(x: x, y: y),
                    control1: CGPoint(x: x1, y: y1),
                    control2: CGPoint(x: x2, y: y2)
                )
            case "Q":
                guard let x1 = readNumber(), let y1 = readNumber(),
                      let x = readNumber(), let y = readNumber()
                else { return path }
                path.addQuadCurve(to: CGPoint(x: x, y: y), control: CGPoint(x: x1, y: y1))
            case "Z", "z":
                path.closeSubpath()
                command = "M"
            default:
                return path
            }
        }
        return path
    }
}

struct BotFaceShape: Shape {
    var svg: String

    func path(in rect: CGRect) -> Path {
        let scale = min(rect.width, rect.height) / 40
        return BotFacePath.shape(from: svg).applying(CGAffineTransform(scaleX: scale, y: scale))
    }
}
