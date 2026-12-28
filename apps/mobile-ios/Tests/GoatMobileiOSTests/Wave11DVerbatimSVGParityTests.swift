import CryptoKit
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#endif

/// Permanent Wave 11D-iOS SSOT drift lock & vector parity test suite.
///
/// Reads ONLY committed repository files relative to `#filePath` (zero `node_modules` dependency,
/// zero `XCTSkip`), verifying verbatim path geometry, lowered SVG primitives (`rect`/`circle`/`ellipse`/`line`),
/// fill-vs-stroke paint, stroke width/cap/join, `fillOpacity`, and brand colors, plus full-asset SHA-256
/// manifests for lockfile-pinned `@pierre/trees@1.0.0-beta.6` and `@tabler/icons@3.44.0`.
final class Wave11DVerbatimSVGParityTests: XCTestCase {
    private static var repoRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent() // repo root
    }

    private func readRepoFile(_ relativePath: String) throws -> String {
        let url = Self.repoRoot.appendingPathComponent(relativePath)
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: url.path),
            "Committed SSOT file missing at \(relativePath)"
        )
        return try String(contentsOf: url, encoding: .utf8)
    }

    private func allRegexCaptures(
        _ pattern: String,
        in text: String,
        group: Int = 1,
        options: NSRegularExpression.Options = [.anchorsMatchLines]
    ) throws -> [String] {
        let regex = try NSRegularExpression(pattern: pattern, options: options)
        let nsRange = NSRange(text.startIndex..., in: text)
        return regex.matches(in: text, range: nsRange).compactMap { match in
            guard match.numberOfRanges > group,
                  let range = Range(match.range(at: group), in: text) else {
                return nil
            }
            return String(text[range])
        }
    }

    private func firstRegexCapture(
        _ pattern: String,
        in text: String,
        group: Int = 1,
        options: NSRegularExpression.Options = [.anchorsMatchLines]
    ) throws -> String {
        let matches = try allRegexCaptures(pattern, in: text, group: group, options: options)
        return try XCTUnwrap(matches.first, "Expected regex match for \(pattern)")
    }

    private func parseViewBoxString(_ vb: String) throws -> CGRect {
        let parts = vb.split(whereSeparator: { $0.isWhitespace }).compactMap { Double($0) }
        XCTAssertEqual(parts.count, 4, "Invalid viewBox: \(vb)")
        return CGRect(x: parts[0], y: parts[1], width: parts[2], height: parts[3])
    }

    private func assertCGRectEqual(_ lhs: CGRect, _ rhs: CGRect, _ message: String) {
        XCTAssertEqual(lhs.origin.x, rhs.origin.x, accuracy: 0.001, message)
        XCTAssertEqual(lhs.origin.y, rhs.origin.y, accuracy: 0.001, message)
        XCTAssertEqual(lhs.size.width, rhs.size.width, accuracy: 0.001, message)
        XCTAssertEqual(lhs.size.height, rhs.size.height, accuracy: 0.001, message)
    }

    private func hexValue(_ hexString: String) throws -> UInt32 {
        let clean = hexString.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "#", with: "")
        return try XCTUnwrap(UInt32(clean, radix: 16), "Invalid hex: \(hexString)")
    }

    private func sha256Hex(_ text: String) -> String {
        let digest = SHA256.hash(data: Data(text.utf8))
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    // MARK: - Lightweight SVG/JSX Element & Paint Parsing Helpers (for full-fidelity drift lock)

    private struct ParsedSVGElement {
        let tag: String
        let attrs: [String: String]
    }

    private func parseAttributes(in attrText: String) throws -> [String: String] {
        let regex = try NSRegularExpression(pattern: #"([a-zA-Z0-9_-]+)\s*=\s*(?:"([^"]*)"|\{([^}]*)\})"#)
        let nsRange = NSRange(attrText.startIndex..., in: attrText)
        var result: [String: String] = [:]
        for match in regex.matches(in: attrText, range: nsRange) {
            let key = String(attrText[Range(match.range(at: 1), in: attrText)!])
            if let qRange = Range(match.range(at: 2), in: attrText) {
                result[key] = String(attrText[qRange])
            } else if let bRange = Range(match.range(at: 3), in: attrText) {
                result[key] = String(attrText[bRange]).trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
        return result
    }

    private func parseSVGElements(in markup: String) throws -> [ParsedSVGElement] {
        let regex = try NSRegularExpression(
            pattern: #"<(path|rect|circle|ellipse|line)\b([\s\S]*?)/>"#,
            options: []
        )
        let nsRange = NSRange(markup.startIndex..., in: markup)
        var elements: [ParsedSVGElement] = []
        for match in regex.matches(in: markup, range: nsRange) {
            let tag = String(markup[Range(match.range(at: 1), in: markup)!])
            let attrText = String(markup[Range(match.range(at: 2), in: markup)!])
            elements.append(ParsedSVGElement(tag: tag, attrs: try parseAttributes(in: attrText)))
        }
        return elements
    }

    private func doubleAttr(_ attrs: [String: String], _ key: String, default fallback: Double? = nil) throws -> CGFloat {
        if let raw = attrs[key], let value = Double(raw) {
            return CGFloat(value)
        }
        if let fallback { return CGFloat(fallback) }
        XCTFail("Missing numeric SVG attribute \(key) in \(attrs)")
        return 0
    }

    private func parsedPath(for element: ParsedSVGElement) throws -> GoatParsedSVGPath {
        switch element.tag {
        case "path":
            let d = try XCTUnwrap(element.attrs["d"], "Missing d on <path>")
            return GoatSVGPathParser.parse(d)
        case "rect":
            return GoatSVGPathParser.rect(
                x: try doubleAttr(element.attrs, "x", default: 0),
                y: try doubleAttr(element.attrs, "y", default: 0),
                width: try doubleAttr(element.attrs, "width"),
                height: try doubleAttr(element.attrs, "height"),
                rx: try doubleAttr(element.attrs, "rx", default: 0),
                ry: element.attrs["ry"].flatMap(Double.init).map { CGFloat($0) }
            )
        case "circle":
            return GoatSVGPathParser.circle(
                cx: try doubleAttr(element.attrs, "cx", default: 0),
                cy: try doubleAttr(element.attrs, "cy", default: 0),
                r: try doubleAttr(element.attrs, "r")
            )
        case "ellipse":
            return GoatSVGPathParser.ellipse(
                cx: try doubleAttr(element.attrs, "cx", default: 0),
                cy: try doubleAttr(element.attrs, "cy", default: 0),
                rx: try doubleAttr(element.attrs, "rx"),
                ry: try doubleAttr(element.attrs, "ry")
            )
        case "line":
            return GoatSVGPathParser.line(
                x1: try doubleAttr(element.attrs, "x1", default: 0),
                y1: try doubleAttr(element.attrs, "y1", default: 0),
                x2: try doubleAttr(element.attrs, "x2", default: 0),
                y2: try doubleAttr(element.attrs, "y2", default: 0)
            )
        default:
            XCTFail("Unsupported SVG primitive tag \(element.tag)")
            return GoatParsedSVGPath(commands: [], issues: ["unsupported"])
        }
    }

    private func parseLineCap(_ raw: String?) -> CGLineCap {
        switch raw {
        case "round": return .round
        case "square": return .square
        default: return .butt
        }
    }

    private func parseLineJoin(_ raw: String?) -> CGLineJoin {
        switch raw {
        case "round": return .round
        case "bevel": return .bevel
        default: return .miter
        }
    }

    private func parseColorSpec(
        _ raw: String,
        currentColorFallback: GoatVectorBrandFill
    ) throws -> GoatVectorBrandFill {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed == "none" { return .none }
        if trimmed == "currentColor" { return currentColorFallback }
        if trimmed.hasPrefix("light-dark(") {
            let hexes = try allRegexCaptures(#"(#[0-9a-fA-F]{6})"#, in: trimmed)
            XCTAssertEqual(hexes.count, 2, "Expected light/dark hex pair in \(trimmed)")
            return .adaptive(lightHex: try hexValue(hexes[0]), darkHex: try hexValue(hexes[1]))
        }
        if trimmed.hasPrefix("#") {
            return .fixed(hex: try hexValue(trimmed))
        }
        XCTFail("Unexpected color spec \(trimmed)")
        return .none
    }

    private func canonicalBrandFillSignature(_ fill: GoatVectorBrandFill?) -> String {
        guard let fill else { return "none" }
        switch fill {
        case .none:
            return "none"
        case .monochromeInk:
            return "ink"
        case .fixed(let hex, _):
            return String(format: "fixed:%06X", hex)
        case .adaptive(let light, let dark, _):
            return String(format: "adaptive:%06X/%06X", light, dark)
        case .linearGradient(let start, let end, let stops):
            let s = stops.map { String(format: "%.2f@%06X@%.2f", $0.location, $0.hex, $0.opacity) }.joined(separator: ",")
            return String(format: "lg:%.3f,%.3f->%.3f,%.3f:%@", start.x, start.y, end.x, end.y, s)
        case .adaptiveLinearGradient(let start, let end, let light, let dark, let stops):
            let s = stops.map { String(format: "%.2f@%.2f", $0.location, $0.opacity) }.joined(separator: ",")
            return String(format: "alg:%.3f,%.3f->%.3f,%.3f:%06X/%06X:%@", start.x, start.y, end.x, end.y, light, dark, s)
        case .radialGradient(let center, let radius, let stops):
            let s = stops.map { String(format: "%.2f@%06X@%.2f", $0.location, $0.hex, $0.opacity) }.joined(separator: ",")
            return String(format: "rg:%.3f,%.3f,%.3f:%@", center.x, center.y, radius, s)
        }
    }

    private func canonicalStrokeSignature(_ stroke: GoatVectorStrokeStyle?) -> String {
        guard let stroke else { return "none" }
        let cap: String
        switch stroke.lineCap {
        case .butt: cap = "butt"
        case .round: cap = "round"
        case .square: cap = "square"
        @unknown default: cap = "unknown"
        }
        let join: String
        switch stroke.lineJoin {
        case .miter: join = "miter"
        case .round: join = "round"
        case .bevel: join = "bevel"
        @unknown default: join = "unknown"
        }
        return String(format: "%.2f:%@:%@", stroke.lineWidth, cap, join)
    }

    private func canonicalLayerSignature(_ layer: GoatVectorLayer) -> String {
        let d = layer.rawPathData ?? "<primitive>"
        let eo = layer.fillRuleEvenOdd ? "1" : "0"
        let fo = String(format: "%.2f", layer.fillOpacity)
        let mo = String(format: "%.2f", layer.monochromeOpacity)
        let bf = canonicalBrandFillSignature(layer.brandFill)
        let st = canonicalStrokeSignature(layer.stroke)
        let bs = canonicalBrandFillSignature(layer.brandStroke)
        return "\(d)|eo=\(eo)|fo=\(fo)|mo=\(mo)|bf=\(bf)|st=\(st)|bs=\(bs)"
    }

    private func assertJSXElementsMatchAsset(
        _ elements: [ParsedSVGElement],
        asset: GoatSVGVectorAsset,
        inheritedStroke: String? = nil,
        inheritedStrokeWidth: String? = nil,
        inheritedLineCap: String? = nil,
        inheritedLineJoin: String? = nil,
        label: String
    ) throws {
        XCTAssertEqual(asset.layers.count, elements.count, "\(label) layer count drift")
        for (idx, element) in elements.enumerated() {
            let layer = asset.layers[idx]
            let expectedParsed = try parsedPath(for: element)
            XCTAssertEqual(layer.parsedPath, expectedParsed, "\(label)[\(idx)] <\(element.tag)> geometry drift")
            if element.tag == "path" {
                XCTAssertEqual(layer.rawPathData, element.attrs["d"], "\(label)[\(idx)] raw d drift")
            }

            let fillAttr = element.attrs["fill"]
            let hasFill = (fillAttr != nil && fillAttr != "none")
            if hasFill {
                let expectedOpacity = element.attrs["fillOpacity"].flatMap(Double.init) ?? 1.0
                XCTAssertEqual(layer.fillOpacity, expectedOpacity, accuracy: 0.0001, "\(label)[\(idx)] fillOpacity drift")
                XCTAssertEqual(layer.monochromeOpacity, expectedOpacity, accuracy: 0.0001, "\(label)[\(idx)] monochromeOpacity drift")
                XCTAssertEqual(layer.brandFill, .monochromeInk, "\(label)[\(idx)] brandFill drift")
            } else {
                XCTAssertEqual(layer.brandFill, .none, "\(label)[\(idx)] must not be filled")
                XCTAssertEqual(layer.fillOpacity, 0.0, accuracy: 0.0001, "\(label)[\(idx)] fillOpacity must be 0")
                XCTAssertEqual(layer.monochromeOpacity, 0.0, accuracy: 0.0001, "\(label)[\(idx)] monochromeOpacity must be 0")
            }

            let strokeAttr = element.attrs["stroke"] ?? inheritedStroke
            if let strokeAttr, strokeAttr != "none" {
                let widthStr = element.attrs["strokeWidth"] ?? element.attrs["stroke-width"] ?? inheritedStrokeWidth
                let width = CGFloat(try XCTUnwrap(widthStr.flatMap(Double.init), "\(label)[\(idx)] missing strokeWidth"))
                let cap = parseLineCap(element.attrs["strokeLinecap"] ?? element.attrs["stroke-linecap"] ?? inheritedLineCap)
                let join = parseLineJoin(element.attrs["strokeLinejoin"] ?? element.attrs["stroke-linejoin"] ?? inheritedLineJoin)
                XCTAssertEqual(
                    layer.stroke,
                    GoatVectorStrokeStyle(lineWidth: width, lineCap: cap, lineJoin: join),
                    "\(label)[\(idx)] stroke style drift"
                )
                XCTAssertEqual(layer.brandStroke, .monochromeInk, "\(label)[\(idx)] brandStroke drift")
            } else {
                XCTAssertNil(layer.stroke, "\(label)[\(idx)] unexpected stroke")
                XCTAssertNil(layer.brandStroke, "\(label)[\(idx)] unexpected brandStroke")
            }
        }
    }

    // MARK: - 1. Providers, Channels & MobileBotSvgChips Verbatim SSOT Parity

    func testProviderOfficialSVGsAndDefsMatchVerbatimByteForByte() throws {
        // 1a. packages/provider-icons/src/assets/{claude,codex,opencode,pi}.svg
        let claudeSvg = try readRepoFile("packages/provider-icons/src/assets/claude.svg")
        let claudePaths = try allRegexCaptures(#"\bd="([^"]+)""#, in: claudeSvg)
        let claudeVB = try parseViewBoxString(try firstRegexCapture(#"viewBox="([^"]+)""#, in: claudeSvg))
        assertCGRectEqual(GoatProviderKind.claude.vectorAsset.viewBox, claudeVB, "claude.svg viewBox")
        XCTAssertEqual(GoatProviderKind.claude.vectorAsset.layers.compactMap(\.rawPathData), claudePaths)

        let codexSvg = try readRepoFile("packages/provider-icons/src/assets/codex.svg")
        let codexPaths = try allRegexCaptures(#"\bd="([^"]+)""#, in: codexSvg)
        let codexVB = try parseViewBoxString(try firstRegexCapture(#"viewBox="([^"]+)""#, in: codexSvg))
        assertCGRectEqual(GoatProviderKind.codex.vectorAsset.viewBox, codexVB, "codex.svg viewBox")
        XCTAssertEqual(GoatProviderKind.codex.vectorAsset.layers.compactMap(\.rawPathData), codexPaths)
        XCTAssertEqual(GoatProviderKind.codex.vectorAsset.layers.first?.fillRuleEvenOdd, true)
        XCTAssertEqual(
            GoatProviderKind.codex.vectorAsset.layers.first?.brandFill,
            .adaptive(lightHex: 0x000000, darkHex: 0xFFFFFF)
        )

        let opencodeSvg = try readRepoFile("packages/provider-icons/src/assets/opencode.svg")
        let opencodePaths = try allRegexCaptures(#"\bd="([^"]+)""#, in: opencodeSvg)
        let opencodeVB = try parseViewBoxString(try firstRegexCapture(#"viewBox="([^"]+)""#, in: opencodeSvg))
        assertCGRectEqual(GoatProviderKind.opencode.vectorAsset.viewBox, opencodeVB, "opencode.svg viewBox")
        XCTAssertEqual(GoatProviderKind.opencode.vectorAsset.layers.compactMap(\.rawPathData), opencodePaths)
        XCTAssertEqual(GoatProviderKind.opencode.vectorAsset.layers[1].fillRuleEvenOdd, false)

        let piSvg = try readRepoFile("packages/provider-icons/src/assets/pi.svg")
        let piPaths = try allRegexCaptures(#"\bd="([^"]+)""#, in: piSvg)
        let piVB = try parseViewBoxString(try firstRegexCapture(#"viewBox="([^"]+)""#, in: piSvg))
        assertCGRectEqual(GoatProviderKind.pi.vectorAsset.viewBox, piVB, "pi.svg viewBox")
        XCTAssertEqual(GoatProviderKind.pi.vectorAsset.layers.compactMap(\.rawPathData), piPaths)

        // 1b. packages/provider-icons/src/providerIconDefs.ts
        let defs = try readRepoFile("packages/provider-icons/src/providerIconDefs.ts")
        let defChecks: [(String, GoatProviderKind)] = [
            ("piIcon", .pi),
            ("opencodeIcon", .opencode),
            ("grokIcon", .grok),
            ("museIcon", .muse),
            ("fxIcon", .fx),
            ("omoIcon", .omo),
            ("mhcIcon", .mhc),
            ("asideIcon", .aside),
            ("devinCloudIcon", .devin),
        ]
        for (constName, kind) in defChecks {
            let block = try firstRegexCapture(
                #"export const "# + constName + #": ProviderIcon = \{([\s\S]*?)\n\s*\};"#,
                in: defs
            )
            let vb = try parseViewBoxString(try firstRegexCapture(#"viewBox:\s*"([^"]+)""#, in: block))
            let ds = try allRegexCaptures(#"\bd:\s*"([^"]+)""#, in: block)
            let asset = kind.vectorAsset
            assertCGRectEqual(asset.viewBox, vb, "\(constName) viewBox mismatch")
            XCTAssertEqual(asset.layers.compactMap(\.rawPathData), ds, "\(constName) verbatim path drift")
        }

        // Verify Muse official gradients & stops match providerIconDefs.ts verbatim
        let museLayers = GoatProviderKind.muse.vectorAsset.layers
        XCTAssertEqual(museLayers.count, 3)
        XCTAssertEqual(museLayers[0].brandFill, .fixed(hex: 0x0081FB))
        XCTAssertEqual(
            museLayers[1].brandFill,
            .linearGradient(
                start: CGPoint(x: 61, y: 117),
                end: CGPoint(x: 259, y: 127),
                stops: [
                    GoatVectorGradientStop(location: 0.0, hex: 0x0064E1),
                    GoatVectorGradientStop(location: 0.4, hex: 0x0064E1),
                    GoatVectorGradientStop(location: 0.83, hex: 0x0073EE),
                    GoatVectorGradientStop(location: 1.0, hex: 0x0082FB),
                ]
            )
        )
        XCTAssertEqual(
            museLayers[2].brandFill,
            .linearGradient(
                start: CGPoint(x: 45, y: 139),
                end: CGPoint(x: 45, y: 66),
                stops: [
                    GoatVectorGradientStop(location: 0.0, hex: 0x0082FB),
                    GoatVectorGradientStop(location: 1.0, hex: 0x0064E0),
                ]
            )
        )

        // 1c. packages/provider-icons/src/antigravityMark.ts (exact 3-layer rebuilt gradient arch)
        let agy = try readRepoFile("packages/provider-icons/src/antigravityMark.ts")
        let agyVB = try parseViewBoxString(try firstRegexCapture(#"viewBox:\s*"([^"]+)""#, in: agy))
        let agyD = try firstRegexCapture(#"\bd:\s*"([^"]+)""#, in: agy)
        let agyAsset = GoatProviderKind.antigravity.vectorAsset
        assertCGRectEqual(agyAsset.viewBox, agyVB, "antigravity viewBox")
        XCTAssertEqual(agyAsset.layers.count, 3)
        for layer in agyAsset.layers {
            XCTAssertEqual(layer.rawPathData, agyD, "antigravity layer path drift")
        }
        XCTAssertEqual(
            agyAsset.layers[0].brandFill,
            .linearGradient(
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
        )
        XCTAssertEqual(
            agyAsset.layers[1].brandFill,
            .linearGradient(
                start: CGPoint(x: 12, y: 3.5),
                end: CGPoint(x: 12, y: 13.5),
                stops: [
                    GoatVectorGradientStop(location: 0.0, hex: 0x3186FF, opacity: 0.0),
                    GoatVectorGradientStop(location: 1.0, hex: 0x3186FF, opacity: 1.0),
                ]
            )
        )
        XCTAssertEqual(
            agyAsset.layers[2].brandFill,
            .radialGradient(
                center: CGPoint(x: 1, y: 23.5),
                radius: 6,
                stops: [
                    GoatVectorGradientStop(location: 0.0, hex: 0x749BFF, opacity: 1.0),
                    GoatVectorGradientStop(location: 1.0, hex: 0x749BFF, opacity: 0.0),
                ]
            )
        )

        // 1d. packages/goat2-client/src/provider-meta/clients.ts (acpRegistryClient)
        let clients = try readRepoFile("packages/goat2-client/src/provider-meta/clients.ts")
        let acpBlock = try firstRegexCapture(
            #"export const acpRegistryClient = \{([\s\S]*?)\} as const satisfies ProviderClientMeta;"#,
            in: clients
        )
        let acpVB = try parseViewBoxString(try firstRegexCapture(#"viewBox:\s*"([^"]+)""#, in: acpBlock))
        let acpPaths = try allRegexCaptures(#"\bd:\s*"([^"]+)""#, in: acpBlock)
        assertCGRectEqual(GoatProviderKind.acp.vectorAsset.viewBox, acpVB, "acp viewBox")
        XCTAssertEqual(GoatProviderKind.acp.vectorAsset.layers.compactMap(\.rawPathData), acpPaths)
        XCTAssertEqual(
            GoatProviderKind.acp.vectorAsset.layers.first?.brandFill,
            .adaptive(lightHex: 0x000000, darkHex: 0xFFFFFF)
        )

        // 1e. Gemini: only the phones draw it, so both must draw the same path.
        let androidGlyphs = try readRepoFile(
            "apps/mobile-android/app/src/main/java/si/goat/mobile/designsystem/components/GoatProviderGlyph.kt"
        )
        let geminiBlock = try firstRegexCapture(#"private val gemini = GoatSvgVectorAsset\(([\s\S]*?)\n    \)"#, in: androidGlyphs)
        let geminiD = try firstRegexCapture(#"\bd = "([^"]+)""#, in: geminiBlock)
        XCTAssertEqual(GoatProviderKind.gemini.vectorAsset.layers.compactMap(\.rawPathData), [geminiD])

        // 1f. apps/web/src/components/chat/ProviderInstanceIcon.tsx (hollow CpuSvgGlyph)
        let providerIconTsx = try readRepoFile("apps/web/src/components/chat/ProviderInstanceIcon.tsx")
        let cpuBlock = try firstRegexCapture(#"function CpuSvgGlyph[\s\S]*?return \(([\s\S]*?)\);"#, in: providerIconTsx)
        let cpuElements = try parseSVGElements(in: cpuBlock)
        XCTAssertEqual(cpuElements.map(\.tag), ["rect", "path"], "CpuSvgGlyph must match <rect> + <path>")
        let cpuSvgHeader = try firstRegexCapture(#"<svg([\s\S]*?)>"#, in: cpuBlock)
        let cpuSvgAttrs = try parseAttributes(in: cpuSvgHeader)
        try assertJSXElementsMatchAsset(
            cpuElements,
            asset: GoatProviderKind.generic.vectorAsset,
            inheritedStroke: cpuSvgAttrs["stroke"],
            inheritedStrokeWidth: cpuSvgAttrs["strokeWidth"],
            inheritedLineCap: cpuSvgAttrs["strokeLinecap"],
            inheritedLineJoin: cpuSvgAttrs["strokeLinejoin"],
            label: "CpuSvgGlyph"
        )
        // Directly assert hollow interior (never a solid filled tile).
        let cpuPath24 = GoatProviderGlyphShape(provider: .generic).path(in: CGRect(x: 0, y: 0, width: 24, height: 24))
        XCTAssertFalse(cpuPath24.contains(CGPoint(x: 12, y: 12)), "CpuSvgGlyph interior must remain hollow")
        XCTAssertTrue(cpuPath24.contains(CGPoint(x: 9, y: 4)), "CpuSvgGlyph top-left pin must be stroked")
    }

    func testAsideProviderAndBrowserGlyphMatchOfficialAsideIconVerbatim() throws {
        XCTAssertEqual(GoatProviderKind.resolve("aside"), .aside)
        XCTAssertEqual(GoatProviderKind.resolve("Aside"), .aside)
        XCTAssertEqual(GoatProviderKind.resolve("Aside Browser"), .aside)
        XCTAssertEqual(GoatProviderKind.aside.displayName, "Aside")

        let defs = try readRepoFile("packages/provider-icons/src/providerIconDefs.ts")
        let asideBlock = try firstRegexCapture(
            #"export const asideIcon: ProviderIcon = \{([\s\S]*?)\n\s*\};"#,
            in: defs
        )
        let expectedVB = try parseViewBoxString(try firstRegexCapture(#"viewBox:\s*"([^"]+)""#, in: asideBlock))
        let expectedPaths = try allRegexCaptures(#"\bd:\s*"([^"]+)""#, in: asideBlock)
        XCTAssertEqual(expectedPaths.count, 1)
        assertCGRectEqual(expectedVB, CGRect(x: 0, y: 0, width: 138, height: 138), "asideIcon viewBox")

        let providerAsset = GoatProviderKind.aside.vectorAsset
        assertCGRectEqual(providerAsset.viewBox, expectedVB, "GoatProviderKind.aside viewBox")
        XCTAssertEqual(providerAsset.layers.compactMap(\.rawPathData), expectedPaths, "GoatProviderKind.aside verbatim path drift")
        XCTAssertTrue(providerAsset.parseIssues.isEmpty, "GoatProviderKind.aside parse issues: \(providerAsset.parseIssues)")
        let providerLayer = try XCTUnwrap(providerAsset.layers.first)
        XCTAssertEqual(providerLayer.brandFill, .monochromeInk)
        XCTAssertEqual(providerLayer.fillOpacity, 1.0, accuracy: 0.0001)
        XCTAssertEqual(providerLayer.monochromeOpacity, 1.0, accuracy: 0.0001)
        XCTAssertNil(providerLayer.stroke)
        XCTAssertNil(providerLayer.brandStroke)

        XCTAssertEqual(GoatBrowserAppKind.aside.vectorAsset, providerAsset, "GoatBrowserAppKind.aside must match official asideIcon")
    }

    func testChannelsAndAll23MobileBotSvgChipsMatchVerbatimSSOT() throws {
        let botChips = try readRepoFile("apps/mobile-ios/Tests/Fixtures/rn-archive/MobileBotSvgChips.txt")

        // Slack
        let slackBlock = try firstRegexCapture(#"const SLACK_MARK:[\s\S]*?=\s*\[([\s\S]*?)\];"#, in: botChips)
        let slackDs = try allRegexCaptures(#"\bd:\s*"([^"]+)""#, in: slackBlock)
        let slackFills = try allRegexCaptures(#"\bfill:\s*"([^"]+)""#, in: slackBlock).map(hexValue)
        XCTAssertEqual(GoatChannelKind.slack.vectorAsset.layers.compactMap(\.rawPathData), slackDs)
        XCTAssertEqual(GoatChannelKind.slack.vectorAsset.layers.map(\.brandFill), slackFills.map { .fixed(hex: $0) })

        // Discord (must preserve even-odd rule so eyes remain cut out)
        let discordBlock = try firstRegexCapture(#"export function MobileDiscordLogo[\s\S]*?return \(([\s\S]*?)\);"#, in: botChips)
        let discordD = try firstRegexCapture(#"\bd="([^"]+)""#, in: discordBlock)
        XCTAssertEqual(GoatChannelKind.discord.vectorAsset.layers.compactMap(\.rawPathData), [discordD])
        XCTAssertEqual(GoatChannelKind.discord.vectorAsset.layers.first?.fillRuleEvenOdd, true, "Discord eyes require even-odd fill")
        XCTAssertEqual(GoatChannelKind.discord.vectorAsset.layers.first?.brandFill, .fixed(hex: 0x5865F2))

        // Telegram
        let telegramBlock = try firstRegexCapture(#"export function MobileTelegramLogo[\s\S]*?return \(([\s\S]*?)\);"#, in: botChips)
        let telegramDs = try allRegexCaptures(#"\bd="([^"]+)""#, in: telegramBlock)
        XCTAssertEqual(GoatChannelKind.telegram.vectorAsset.layers.compactMap(\.rawPathData), telegramDs)
        XCTAssertNotNil(GoatChannelKind.telegram.vectorAsset.monochromeCutout)

        // All 23 MobileBotSvgChips ICON_PATHS (stroke-only 1.75 round/round, fill none, monochromeOpacity 0)
        let iconPathsBlock = try firstRegexCapture(#"export const ICON_PATHS:[\s\S]*?=\s*\{([\s\S]*?)\n\};"#, in: botChips)
        XCTAssertEqual(GoatBotChipIconKind.allCases.count, 23)
        for kind in GoatBotChipIconKind.allCases {
            let escapedKey = NSRegularExpression.escapedPattern(for: kind.rawValue)
            let entryPattern = #"(?:""# + escapedKey + #""|"# + escapedKey + #"):\s*\[([\s\S]*?)\]"#
            let entry = try firstRegexCapture(entryPattern, in: iconPathsBlock)
            let expectedDs = try allRegexCaptures(#""([^"]+)""#, in: entry)
            let asset = kind.vectorAsset
            XCTAssertEqual(asset.layers.compactMap(\.rawPathData), expectedDs, "MobileBotSvgChips drift for \(kind.rawValue)")
            for layer in asset.layers {
                XCTAssertEqual(layer.brandFill, .none, "MobileBotSvgChips \(kind.rawValue) must be stroke-only")
                XCTAssertEqual(layer.fillOpacity, 0.0, accuracy: 0.0001)
                XCTAssertEqual(layer.monochromeOpacity, 0.0, accuracy: 0.0001)
                XCTAssertEqual(layer.stroke, GoatVectorStrokeStyle(lineWidth: 1.75, lineCap: .round, lineJoin: .round))
                XCTAssertEqual(layer.brandStroke, .monochromeInk)
            }
        }
    }

    // MARK: - 2. Browser App & SurfaceUseIcons Verbatim SSOT Parity

    func testBrowserAppSurfaceUseEnginePillAndPinnedTablerParity() throws {
        // 2a. SurfaceUseIcons.tsx (mobile + web parity: every rect/circle/ellipse/line/path + paint & strokeWidth)
        let mobileSurface = try readRepoFile("apps/mobile-ios/Tests/Fixtures/rn-archive/SurfaceUseIcons.txt")
        let webSurface = try readRepoFile("apps/web/src/components/icons/SurfaceUseIcons.tsx")
        let surfaceSpecs: [(fnName: String, kind: GoatBrowserAppKind)] = [
            ("ComputerUseIcon", .computer),
            ("PhoneUseIcon", .phone),
            ("BrowserUseIcon", .browser),
        ]
        for (fnName, kind) in surfaceSpecs {
            let webBlock = try firstRegexCapture(#"export function "# + fnName + #"[\s\S]*?<svg([\s\S]*?)</svg>"#, in: webSurface)
            let webElements = try parseSVGElements(in: webBlock)
            XCTAssertFalse(webElements.isEmpty, "No SVG elements parsed for web \(fnName)")

            // Mobile react-native-svg uses <ThemedSvg> and capitalized <Rect>/<Circle>/<Ellipse>/<Line>/<Path>
            let mobileBlock = try firstRegexCapture(#"export function "# + fnName + #"[\s\S]*?<ThemedSvg([\s\S]*?)</ThemedSvg>"#, in: mobileSurface)
            let normalizedMobileBlock = mobileBlock
                .replacingOccurrences(of: "<Rect", with: "<rect")
                .replacingOccurrences(of: "<Circle", with: "<circle")
                .replacingOccurrences(of: "<Ellipse", with: "<ellipse")
                .replacingOccurrences(of: "<Line", with: "<line")
                .replacingOccurrences(of: "<Path", with: "<path")
            let mobileElements = try parseSVGElements(in: normalizedMobileBlock)
            XCTAssertEqual(mobileElements.map(\.tag), webElements.map(\.tag), "\(fnName) mobile vs web element tags drift")
            for (i, (mEl, wEl)) in zip(mobileElements, webElements).enumerated() {
                XCTAssertEqual(
                    try parsedPath(for: mEl),
                    try parsedPath(for: wEl),
                    "\(fnName)[\(i)] mobile vs web geometry drift"
                )
            }

            try assertJSXElementsMatchAsset(webElements, asset: kind.vectorAsset, label: fnName)
        }

        // 2b. BrowserEnginePill.tsx (aside renders official asideIcon filled monochrome; ego <circle> + <path>, strokeWidth 2 round/round, fill none)
        let enginePill = try readRepoFile("apps/web/src/browser/BrowserEnginePill.tsx")
        let asideBlock = try firstRegexCapture(#"if \(engine === "aside"\)[\s\S]*?(<svg[\s\S]*?</svg>)"#, in: enginePill)
        let asideHeader = try parseAttributes(in: try firstRegexCapture(#"<svg([\s\S]*?)>"#, in: asideBlock))
        XCTAssertEqual(asideHeader["viewBox"], "asideIcon.viewBox")
        XCTAssertEqual(asideHeader["fill"], "currentColor")
        XCTAssertTrue(asideBlock.contains("asideIcon.paths"))

        let providerDefs = try readRepoFile("packages/provider-icons/src/providerIconDefs.ts")
        let asideDefBlock = try firstRegexCapture(
            #"export const asideIcon: ProviderIcon = \{([\s\S]*?)\n\s*\};"#,
            in: providerDefs
        )
        let asideVB = try parseViewBoxString(try firstRegexCapture(#"viewBox:\s*"([^"]+)""#, in: asideDefBlock))
        let asidePaths = try allRegexCaptures(#"\bd:\s*"([^"]+)""#, in: asideDefBlock)
        let asideBrowserAsset = GoatBrowserAppKind.aside.vectorAsset
        assertCGRectEqual(asideBrowserAsset.viewBox, asideVB, "BrowserEngineIcon(aside) viewBox")
        XCTAssertEqual(asideBrowserAsset.layers.compactMap(\.rawPathData), asidePaths, "BrowserEngineIcon(aside) verbatim path drift")
        XCTAssertEqual(asideBrowserAsset.layers.first?.brandFill, .monochromeInk)
        XCTAssertNil(asideBrowserAsset.layers.first?.stroke)
        XCTAssertNil(asideBrowserAsset.layers.first?.brandStroke)

        let egoBlock = try firstRegexCapture(#"if \(engine === "ego"\)[\s\S]*?(<svg[\s\S]*?</svg>)"#, in: enginePill)
        let egoHeader = try parseAttributes(in: try firstRegexCapture(#"<svg([\s\S]*?)>"#, in: egoBlock))
        let egoElements = try parseSVGElements(in: egoBlock)
        XCTAssertEqual(egoElements.map(\.tag), ["circle", "path"], "Ego mark must lock both <circle> and <path>")
        try assertJSXElementsMatchAsset(
            egoElements,
            asset: GoatBrowserAppKind.ego.vectorAsset,
            inheritedStroke: egoHeader["stroke"],
            inheritedStrokeWidth: egoHeader["strokeWidth"],
            inheritedLineCap: egoHeader["strokeLinecap"],
            inheritedLineJoin: egoHeader["strokeLinejoin"],
            label: "BrowserEngineIcon(ego)"
        )

        // 2c. Pinned @tabler/icons@3.44.0 full-asset manifest SHA-256 (paths + fill + stroke + brandStroke)
        let tablerKinds: [GoatBrowserAppKind] = [.chrome, .safari, .arc, .edge, .firefox, .opera, .vivaldi]
        for kind in tablerKinds {
            let ds = kind.vectorAsset.layers.compactMap(\.rawPathData)
            XCTAssertFalse(ds.isEmpty, "\(kind) must define Tabler paths")
            XCTAssertFalse(ds.contains("M0 0h24v24H0z"), "\(kind) must strip empty Tabler bounding-box spacer path")
            for layer in kind.vectorAsset.layers {
                XCTAssertEqual(layer.brandFill, .none, "\(kind) Tabler outline must not be filled")
                XCTAssertEqual(layer.fillOpacity, 0.0, accuracy: 0.0001)
                XCTAssertEqual(layer.monochromeOpacity, 0.0, accuracy: 0.0001)
                XCTAssertEqual(layer.stroke, GoatVectorStrokeStyle(lineWidth: 2.0, lineCap: .round, lineJoin: .round))
                XCTAssertNotNil(layer.brandStroke)
            }
        }
        let manifest = tablerKinds.map { kind in
            let sigs = kind.vectorAsset.layers.map(canonicalLayerSignature).joined(separator: "||")
            return "\(kind.rawValue)|0 0 24 24|\(sigs)"
        }.joined(separator: "\n")
        XCTAssertEqual(
            sha256Hex(manifest),
            "7bb462097bad4a38cd6cf2cec876502c9cced270732bece78e5fc180d0153523",
            "Pinned @tabler/icons@3.44.0 browser full-asset manifest drifted"
        )
    }

    // MARK: - 3. File Entry (Pierre + Custom Sprite) & Context Chips Verbatim SSOT Parity

    func testFileEntryCustomSpriteColorsAndPinnedPierreBuiltInsParity() throws {
        // 3a. ALL 23 custom GOAT_FILE_ICON_SPRITE symbols in apps/web/src/pierre-icons.ts
        //     Full geometry (<rect> + <path>), fill-vs-stroke paint, strokeWidth/cap/join, and light-dark colors!
        let pierreIconsTs = try readRepoFile("apps/web/src/pierre-icons.ts")
        let docColorsBlock = try firstRegexCapture(#"const DOCUMENT_ICON_COLORS:[\s\S]*?=\s*\{([\s\S]*?)\};"#, in: pierreIconsTs)
        let docColorRegex = try NSRegularExpression(pattern: #""([^"]+)":\s*"([^"]+)""#)
        var docColors: [String: String] = [:]
        for match in docColorRegex.matches(in: docColorsBlock, range: NSRange(docColorsBlock.startIndex..., in: docColorsBlock)) {
            let key = String(docColorsBlock[Range(match.range(at: 1), in: docColorsBlock)!])
            let val = String(docColorsBlock[Range(match.range(at: 2), in: docColorsBlock)!])
            docColors[key] = val
        }
        XCTAssertEqual(docColors.count, 5, "Expected 5 DOCUMENT_ICON_COLORS entries")

        let spriteBody = try firstRegexCapture(#"const GOAT_FILE_ICON_SPRITE = `([\s\S]*?)`;"#, in: pierreIconsTs)
        let symbolRegex = try NSRegularExpression(pattern: #"<symbol id="([^"]+)"([^>]*)>([\s\S]*?)</symbol>"#)
        let matches = symbolRegex.matches(in: spriteBody, range: NSRange(spriteBody.startIndex..., in: spriteBody))
        XCTAssertEqual(matches.count, 23, "Expected all 23 custom GOAT_FILE_ICON_SPRITE symbols")

        let defaultTint = GoatVectorBrandFill.adaptive(lightHex: 0x84848A, darkHex: 0xADADB1)

        for match in matches {
            let id = String(spriteBody[Range(match.range(at: 1), in: spriteBody)!])
            let attrs = String(spriteBody[Range(match.range(at: 2), in: spriteBody)!])
            let rawBody = String(spriteBody[Range(match.range(at: 3), in: spriteBody)!])
            let body = rawBody.replacingOccurrences(
                of: "${DOCUMENT_ICON_COLORS[\"\(id)\"]}",
                with: docColors[id] ?? ""
            )
            let token = id
                .replacingOccurrences(of: "goat-file-icon-", with: "")
                .replacingOccurrences(of: "goat-tree-icon-", with: "")
            let kind = try XCTUnwrap(GoatFileEntryKind(rawValue: token), "Missing GoatFileEntryKind case for \(id)")
            let expectedVB = try parseViewBoxString(try firstRegexCapture(#"viewBox="([^"]+)""#, in: attrs))
            assertCGRectEqual(kind.vectorAsset.viewBox, expectedVB, "\(id) viewBox drift")

            // Extract inherited <g ...> attributes if present
            let groupMatches = try allRegexCaptures(#"<g\b([^>]*)>"#, in: body)
            let groupAttrs = try groupMatches.first.map { try parseAttributes(in: $0) } ?? [:]

            let elements = try parseSVGElements(in: body)
            XCTAssertEqual(kind.vectorAsset.layers.count, elements.count, "\(id) layer count drift")

            for (idx, element) in elements.enumerated() {
                let layer = kind.vectorAsset.layers[idx]
                XCTAssertEqual(layer.parsedPath, try parsedPath(for: element), "\(id)[\(idx)] geometry drift")
                if element.tag == "path" {
                    XCTAssertEqual(layer.rawPathData, element.attrs["d"], "\(id)[\(idx)] d drift")
                }

                // Resolve effective attributes (element overrides <g>)
                let effFill = element.attrs["fill"] ?? groupAttrs["fill"]
                let effStroke = element.attrs["stroke"] ?? groupAttrs["stroke"]
                let effStyle = element.attrs["style"] ?? groupAttrs["style"] ?? ""
                let styleFill = try allRegexCaptures(#"\bfill:\s*([^;"]+)"#, in: effStyle).first
                let styleStroke = try allRegexCaptures(#"\bstroke:\s*([^;"]+)"#, in: effStyle).first

                let resolvedFillSpec = styleFill ?? effFill
                let resolvedStrokeSpec = styleStroke ?? effStroke

                if resolvedFillSpec == "none" {
                    XCTAssertEqual(layer.brandFill, .none, "\(id)[\(idx)] fill=none must stay .none")
                    XCTAssertEqual(layer.fillOpacity, 0.0, accuracy: 0.0001)
                    XCTAssertEqual(layer.monochromeOpacity, 0.0, accuracy: 0.0001)
                } else if let fillSpec = resolvedFillSpec {
                    let expectedBrandFill = try parseColorSpec(fillSpec, currentColorFallback: defaultTint)
                    XCTAssertEqual(layer.brandFill, expectedBrandFill, "\(id)[\(idx)] brandFill drift")
                    XCTAssertEqual(layer.fillOpacity, 1.0, accuracy: 0.0001)
                    XCTAssertEqual(layer.monochromeOpacity, 1.0, accuracy: 0.0001)
                } else {
                    XCTFail("\(id)[\(idx)] missing fill specification in sprite")
                }

                if let strokeSpec = resolvedStrokeSpec, strokeSpec != "none" {
                    let expectedBrandStroke = try parseColorSpec(strokeSpec, currentColorFallback: defaultTint)
                    let widthStr = element.attrs["stroke-width"] ?? groupAttrs["stroke-width"]
                    let width = CGFloat(try XCTUnwrap(widthStr.flatMap(Double.init), "\(id)[\(idx)] missing stroke-width"))
                    let cap = parseLineCap(element.attrs["stroke-linecap"] ?? groupAttrs["stroke-linecap"])
                    let join = parseLineJoin(element.attrs["stroke-linejoin"] ?? groupAttrs["stroke-linejoin"])
                    XCTAssertEqual(
                        layer.stroke,
                        GoatVectorStrokeStyle(lineWidth: width, lineCap: cap, lineJoin: join),
                        "\(id)[\(idx)] stroke style drift"
                    )
                    XCTAssertEqual(layer.brandStroke, expectedBrandStroke, "\(id)[\(idx)] brandStroke color drift")
                } else {
                    XCTAssertNil(layer.stroke, "\(id)[\(idx)] filled symbol must not have stroke")
                    XCTAssertNil(layer.brandStroke, "\(id)[\(idx)] filled symbol must not have brandStroke")
                }
            }
        }

        // 3b. Verify ALL 52 ICON_COLORS in apps/web/src/components/chat/PierreEntryIcon.tsx + font -> default fallback
        let pierreEntryTsx = try readRepoFile("apps/web/src/components/chat/PierreEntryIcon.tsx")
        let colorsBlock = try firstRegexCapture(#"const ICON_COLORS:[\s\S]*?=\s*\{([\s\S]*?)\};"#, in: pierreEntryTsx)
        let colorRegex = try NSRegularExpression(
            pattern: #"^\s*([a-zA-Z0-9_]+):\s*\["(#[0-9a-fA-F]{6})",\s*"(#[0-9a-fA-F]{6})"\],"#,
            options: .anchorsMatchLines
        )
        let colorMatches = colorRegex.matches(in: colorsBlock, range: NSRange(colorsBlock.startIndex..., in: colorsBlock))
        XCTAssertEqual(colorMatches.count, 52, "Expected 52 ICON_COLORS entries in web PierreEntryIcon.tsx")

        for match in colorMatches {
            let token = String(colorsBlock[Range(match.range(at: 1), in: colorsBlock)!])
            let light = try hexValue(String(colorsBlock[Range(match.range(at: 2), in: colorsBlock)!]))
            let dark = try hexValue(String(colorsBlock[Range(match.range(at: 3), in: colorsBlock)!]))
            let kind = try XCTUnwrap(GoatFileEntryKind(rawValue: token), "Missing built-in file token \(token)")
            let firstFill = try XCTUnwrap(kind.vectorAsset.layers.first?.brandFill)
            XCTAssertEqual(
                firstFill,
                .adaptive(lightHex: light, darkHex: dark),
                "ICON_COLORS Light/Dark drift for \(token)"
            )
        }
        // `font` is absent from web ICON_COLORS and must fall through to `default` (#84848A / #ADADB1).
        XCTAssertEqual(GoatFileEntryKind.font.vectorAsset.layers.first?.brandFill, defaultTint)

        // Explicitly verify Next.js middle diagonal adaptive linear gradient (url(#a) fade).
        XCTAssertEqual(
            GoatFileEntryKind.nextjs.vectorAsset.layers[1].brandFill,
            .adaptiveLinearGradient(
                start: CGPoint(x: 4.522, y: 3.943),
                end: CGPoint(x: 14, y: 16),
                lightHex: 0x84848A,
                darkHex: 0xADADB1,
                stopOpacities: [
                    GoatVectorOpacityStop(location: 0, opacity: 1),
                    GoatVectorOpacityStop(location: 1, opacity: 0),
                ]
            )
        )

        // 3c. Verify all 56 markdownFileIcons.generated.ts tokens exist in GoatFileEntryKind
        let mdGen = try readRepoFile("apps/mobile-ios/Tests/Fixtures/rn-archive/markdownFileIcons.txt")
        let mdTokens = try allRegexCaptures(#"^\s*([a-zA-Z0-9_]+):\s*require\("#, in: mdGen)
        XCTAssertEqual(mdTokens.count, 56)
        for token in mdTokens {
            XCTAssertNotNil(GoatFileEntryKind(rawValue: token), "Missing markdownFileIcons token \(token)")
        }

        // 3d. Pinned @pierre/trees@1.0.0-beta.6 full-asset 53-token SHA-256 lock
        //     Hashes verbatim paths + fillRuleEvenOdd + fillOpacity + monochromeOpacity + brandFill/gradient + stroke/brandStroke.
        let builtInKinds: [GoatFileEntryKind] = [
            .astro, .babel, .bash, .biome, .bootstrap, .browserslist, .bun, .c, .claude, .cpp,
            .css, .database, .default, .docker, .eslint, .font, .git, .go, .graphql, .html,
            .image, .javascript, .json, .markdown, .mcp, .nextjs, .npm, .oxc, .postcss, .prettier,
            .python, .react, .ruby, .rust, .sass, .stylelint, .svelte, .svg, .svgo, .swift,
            .table, .tailwind, .terraform, .text, .typescript, .vite, .vscode, .vue, .wasm, .webpack,
            .yml, .zig, .zip,
        ]
        XCTAssertEqual(builtInKinds.count, 53)
        let pierreManifest = builtInKinds.map { kind in
            let sigs = kind.vectorAsset.layers.map(canonicalLayerSignature).joined(separator: "||")
            return "\(kind.rawValue)|0 0 16 16|\(sigs)"
        }.joined(separator: "\n")
        XCTAssertEqual(
            sha256Hex(pierreManifest),
            "1fa4f3787965556f1ce0d8c43d67d8d5e8010f448eb5d1c0484292ec6627f469",
            "Pinned @pierre/trees@1.0.0-beta.6 built-in 53-icon full-asset manifest drifted"
        )
    }

    func testContextChipsAndDirectoryFolderMatchCommittedSolarAndNodesSSOT() throws {
        // Verify 100% key coverage of apps/mobile/src/lib/contextChipIcons.generated.ts
        let chipGen = try readRepoFile("apps/mobile-ios/Tests/Fixtures/rn-archive/contextChipIcons.txt")
        let keys = try allRegexCaptures(#"^\s*(?:"([^"]+)"|([a-zA-Z0-9_]+)):\s*require\("#, in: chipGen, group: 0)
        XCTAssertEqual(keys.count, 15, "Expected all 15 CONTEXT_CHIP_ICON_SOURCES keys")
        XCTAssertEqual(GoatContextChipIconKind.allCases.count, 15)

        let solarGen = try readRepoFile("apps/web/src/lib/solar/solar.generated.ts")
        func assertSolarIconMatches(exportName: String, asset: GoatSVGVectorAsset) throws {
            let jsonLiteral = try firstRegexCapture(#"export const "# + exportName + #": IconNode = ([^;]+);"#, in: solarGen)
            let raw = try JSONSerialization.jsonObject(with: Data(jsonLiteral.utf8))
            let nodes = try XCTUnwrap(raw as? [[Any]], "Invalid IconNode JSON for solar.\(exportName)")
            XCTAssertEqual(asset.layers.count, nodes.count, "solar.\(exportName) layer count drift")
            for (idx, tuple) in nodes.enumerated() {
                let tag = try XCTUnwrap(tuple.first as? String)
                let attrs = try XCTUnwrap(tuple.last as? [String: String])
                let element = ParsedSVGElement(tag: tag, attrs: attrs)
                let layer = asset.layers[idx]
                XCTAssertEqual(layer.parsedPath, try parsedPath(for: element), "solar.\(exportName)[\(idx)] <\(tag)> geometry drift")
                if tag == "path" {
                    XCTAssertEqual(layer.rawPathData, attrs["d"], "solar.\(exportName)[\(idx)] raw d drift")
                }
                XCTAssertEqual(layer.brandFill, .none, "solar.\(exportName)[\(idx)] must be stroke-only")
                XCTAssertEqual(layer.fillOpacity, 0.0, accuracy: 0.0001)
                XCTAssertEqual(layer.monochromeOpacity, 0.0, accuracy: 0.0001)
                let width = CGFloat(try XCTUnwrap(attrs["stroke-width"].flatMap(Double.init)))
                let cap = parseLineCap(attrs["stroke-linecap"])
                let join = parseLineJoin(attrs["stroke-linejoin"])
                XCTAssertEqual(
                    layer.stroke,
                    GoatVectorStrokeStyle(lineWidth: width, lineCap: cap, lineJoin: join),
                    "solar.\(exportName)[\(idx)] stroke style drift"
                )
                XCTAssertEqual(layer.brandStroke, .monochromeInk)
            }
        }

        try assertSolarIconMatches(exportName: "folder", asset: GoatFileEntryKind.directory.vectorAsset)
        try assertSolarIconMatches(exportName: "circleDashed", asset: GoatContextChipIconKind.circleDashed.vectorAsset)
        try assertSolarIconMatches(exportName: "clapperboardPlay", asset: GoatContextChipIconKind.film.vectorAsset)
        try assertSolarIconMatches(exportName: "gitGraph", asset: GoatContextChipIconKind.gitMerge.vectorAsset)
        try assertSolarIconMatches(exportName: "gitPullRequest", asset: GoatContextChipIconKind.gitPullRequestArrow.vectorAsset)
        try assertSolarIconMatches(exportName: "gallery", asset: GoatContextChipIconKind.image.vectorAsset)
        try assertSolarIconMatches(exportName: "chatRound", asset: GoatContextChipIconKind.messageCircle.vectorAsset)
        try assertSolarIconMatches(exportName: "chatRoundDots", asset: GoatContextChipIconKind.messagesSquare.vectorAsset)
        try assertSolarIconMatches(exportName: "cursorSquare", asset: GoatContextChipIconKind.mousePointerClick.vectorAsset)
        try assertSolarIconMatches(exportName: "box", asset: GoatContextChipIconKind.skill.vectorAsset)

        // Terminal prompt node from apps/web/src/lib/solar/nodes.ts (1.5px stroke prompt)
        let nodesTs = try readRepoFile("apps/web/src/lib/solar/nodes.ts")
        let termBlock = try firstRegexCapture(#"export const TERMINAL_PROMPT_NODE: IconNode = \[([\s\S]*?)\];"#, in: nodesTs)
        let termDs = try allRegexCaptures(#"\bd:\s*"([^"]+)""#, in: termBlock)
        let termAsset = GoatContextChipIconKind.terminal.vectorAsset
        XCTAssertEqual(termAsset.layers.compactMap(\.rawPathData), termDs)
        XCTAssertEqual(termAsset.layers.count, 2)
        XCTAssertEqual(termAsset.layers[0].brandFill, .none)
        XCTAssertEqual(termAsset.layers[0].monochromeOpacity, 0.0, accuracy: 0.0001)
        XCTAssertEqual(termAsset.layers[0].stroke, GoatVectorStrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .round))
        XCTAssertEqual(termAsset.layers[1].brandFill, .none)
        XCTAssertEqual(termAsset.layers[1].monochromeOpacity, 0.0, accuracy: 0.0001)
        XCTAssertEqual(termAsset.layers[1].stroke, GoatVectorStrokeStyle(lineWidth: 1.5, lineCap: .round, lineJoin: .miter))

        // Surface use context chips reuse exact BrowserAppIcon -> SurfaceUseIcons assets
        XCTAssertEqual(GoatContextChipIconKind.globe.vectorAsset, GoatBrowserAppKind.browser.vectorAsset)
        XCTAssertEqual(GoatContextChipIconKind.monitor.vectorAsset, GoatBrowserAppKind.computer.vectorAsset)
        XCTAssertEqual(GoatContextChipIconKind.smartphone.vectorAsset, GoatBrowserAppKind.phone.vectorAsset)
    }

    // MARK: - 4. Geometry, Bounds & Zero-Rect Safety Across ALL 145 Vector Glyphs

    func testAll145VectorGlyphsParseCleanlyProduceBoundedPathsAndSurviveZeroRect() {
        let sizes: [CGFloat] = [14, 16, 18, 20, 24]
        var totalChecked = 0

        func verify(_ name: String, asset: GoatSVGVectorAsset) {
            totalChecked += 1
            XCTAssertFalse(asset.layers.isEmpty, "\(name) has no layers")
            XCTAssertGreaterThan(asset.viewBox.width, 0, "\(name) invalid viewBox width")
            XCTAssertGreaterThan(asset.viewBox.height, 0, "\(name) invalid viewBox height")
            XCTAssertTrue(asset.parseIssues.isEmpty, "\(name) had SVG parse issues: \(asset.parseIssues)")
            XCTAssertTrue(asset.combinedMonochromePath(in: .zero).isEmpty, "\(name) zero-rect must be empty")

            for size in sizes {
                let rect = CGRect(x: 0, y: 0, width: size, height: size)
                let path = asset.combinedMonochromePath(in: rect)
                XCTAssertFalse(path.isEmpty, "\(name) path empty at \(size)pt")
                let bounds = path.boundingRect
                XCTAssertTrue(bounds.origin.x.isFinite && bounds.origin.y.isFinite)
                XCTAssertTrue(bounds.size.width.isFinite && bounds.size.height.isFinite)
                XCTAssertGreaterThan(bounds.width, size * 0.2, "\(name) unexpectedly tiny width at \(size)pt")
                XCTAssertGreaterThan(bounds.height, size * 0.2, "\(name) unexpectedly tiny height at \(size)pt")
                XCTAssertGreaterThanOrEqual(bounds.minX, -size * 0.2, "\(name) minX out of bounds at \(size)pt")
                XCTAssertGreaterThanOrEqual(bounds.minY, -size * 0.2, "\(name) minY out of bounds at \(size)pt")
                XCTAssertLessThanOrEqual(bounds.maxX, size * 1.2, "\(name) maxX out of bounds at \(size)pt")
                XCTAssertLessThanOrEqual(bounds.maxY, size * 1.2, "\(name) maxY out of bounds at \(size)pt")
            }
        }

        for kind in GoatProviderKind.allCases { verify("provider.\(kind.rawValue)", asset: kind.vectorAsset) }
        for kind in GoatChannelKind.allCases { verify("channel.\(kind.rawValue)", asset: kind.vectorAsset) }
        for kind in GoatBotChipIconKind.allCases { verify("botChip.\(kind.rawValue)", asset: kind.vectorAsset) }
        for kind in GoatBrowserAppKind.allCases { verify("browser.\(kind.rawValue)", asset: kind.vectorAsset) }
        for kind in GoatFileEntryKind.allCases { verify("file.\(kind.rawValue)", asset: kind.vectorAsset) }
        for kind in GoatContextChipIconKind.allCases { verify("chip.\(kind.rawValue)", asset: kind.vectorAsset) }

        XCTAssertEqual(totalChecked, 145, "Expected 15 providers + 3 channels + 23 bot chips + 12 browsers + 77 files + 15 chips = 145 glyphs")
    }

    // MARK: - 5. Resolver Tests (Browser, Pierre vs Markdown File Entry, Context Chips)

    func testBrowserAndFileEntryResolversMatchCanonicalRules() {
        // Browser & Surface resolution
        XCTAssertEqual(GoatBrowserAppKind.resolve("Google Chrome"), .chrome)
        XCTAssertEqual(GoatBrowserAppKind.resolve("com.google.Chrome"), .chrome)
        XCTAssertEqual(GoatBrowserAppKind.resolve("Safari"), .safari)
        XCTAssertEqual(GoatBrowserAppKind.resolve("com.apple.Safari"), .safari)
        XCTAssertEqual(GoatBrowserAppKind.resolve("Arc"), .arc)
        XCTAssertEqual(GoatBrowserAppKind.resolve("company.thebrowser.Browser"), .arc)
        XCTAssertEqual(GoatBrowserAppKind.resolve("Microsoft Edge"), .edge)
        XCTAssertEqual(GoatBrowserAppKind.resolve("Firefox"), .firefox)
        XCTAssertEqual(GoatBrowserAppKind.resolve("Opera"), .opera)
        XCTAssertEqual(GoatBrowserAppKind.resolve("Vivaldi"), .vivaldi)
        XCTAssertEqual(GoatBrowserAppKind.resolve("aside"), .aside)
        XCTAssertEqual(GoatBrowserAppKind.resolve("ego"), .ego)
        XCTAssertEqual(GoatBrowserAppKind.resolve("computer"), .computer)
        XCTAssertEqual(GoatBrowserAppKind.resolve("phone"), .phone)
        // Brave and unknown fall back cleanly to bespoke GOAT BrowserUseIcon (no fabricated SVG).
        XCTAssertEqual(GoatBrowserAppKind.resolve("Brave Browser"), .browser)
        XCTAssertEqual(GoatBrowserAppKind.resolve(nil), .browser)
        XCTAssertEqual(GoatBrowserAppKind.resolve("unknown-browser"), .browser)

        // Pierre resolver vs Markdown resolver explicit parity
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "Sources/DesignSystem", kind: .directory), .directory)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "apps/mobile-ios/Sources/App.swift:42:8"), .swift)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "Cargo.toml"), .toml)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "AGENTS.md"), .agents)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "pnpm-lock.yaml"), .pnpm)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "tsconfig.json"), .typescript)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "tsconfig.app.json"), .json)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: ".prettierrc.toml"), .toml)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "bunfig.toml"), .toml)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "report.pdf"), .pdf)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "metrics.csv"), .spreadsheet)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "photo.heic"), .image)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "Main.kt"), .kotlin)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "changes.patch"), .diff)
        // Complete @pierre/trees@1.0.0-beta.6 filename & extension tail
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "vendor/bootstrap.min.css"), .bootstrap)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "vendor/bootstrap.bundle.min.js"), .bootstrap)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: ".editorconfig"), .text)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "config.json5"), .json)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "events.jsonl"), .json)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "server.log"), .text)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "module.wat"), .wasm)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "Inter.ttf"), .font)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "tool.mcp"), .mcp)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "Bridge.mm"), .cpp)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "scan.tiff"), .image)
        XCTAssertEqual(GoatFileEntryKind.resolvePierre(path: "release.xz"), .zip)

        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "metrics.csv"), .table)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "report.pdf"), .default)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "photo.heic"), .default)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "clip.mp4"), .video)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "src/index.tsx"), .react)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "vendor/bootstrap.min.css"), .css)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "tsconfig.app.json"), .typescript)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: ".prettierrc.toml"), .prettier)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "bunfig.toml"), .bun)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "scan.tiff"), .default)
        XCTAssertEqual(GoatFileEntryKind.resolveMarkdown(path: "release.xz"), .default)

        // Context chip resolver
        for kind in GoatContextChipIconKind.allCases {
            XCTAssertEqual(GoatContextChipIconKind.resolve(kind.rawValue), kind)
        }
        XCTAssertNil(GoatContextChipIconKind.resolve("nonexistent-chip"))
    }

    // MARK: - 6. Opt-In 2x Light & Dark Master SVG Contact Sheet (for visual inspection)

    @MainActor
    func testOptInRenderMasterSVGContactSheet() throws {
        guard let outputPath = ProcessInfo.processInfo.environment["GOAT_WAVE11D_CONTACT_SHEET_PATH"],
              !outputPath.isEmpty else {
            return
        }
        #if canImport(AppKit)
        let sheet = HStack(alignment: .top, spacing: 24) {
            Self.masterColumn(title: "LIGHT — Verbatim Official SVG Pack (145 Glyphs)", palette: .light, scheme: .light)
            Self.masterColumn(title: "DARK — Verbatim Official SVG Pack (145 Glyphs)", palette: .dark, scheme: .dark)
        }
        .padding(24)
        .background(GoatColorPalette.light.border.color)

        let renderer = ImageRenderer(content: sheet)
        renderer.scale = 2.0
        guard let cgImage = renderer.cgImage else {
            XCTFail("ImageRenderer failed to produce CGImage for Master SVG Contact Sheet")
            return
        }
        let rep = NSBitmapImageRep(cgImage: cgImage)
        guard let png = rep.representation(using: .png, properties: [:]) else {
            XCTFail("Failed to encode Master SVG Contact Sheet PNG")
            return
        }
        let url = URL(fileURLWithPath: outputPath)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try png.write(to: url)
        #endif
    }

    @MainActor
    private static func masterColumn(title: String, palette: GoatColorPalette, scheme: ColorScheme) -> some View {
        let gridColumns = Array(repeating: GridItem(.fixed(82), spacing: 8), count: 7)
        return VStack(alignment: .leading, spacing: 14) {
            Text(title)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.foreground.color)

            Self.sectionHeader("Providers (16 — Mono + Brand)", palette: palette)
            LazyVGrid(columns: gridColumns, spacing: 8) {
                ForEach(GoatProviderKind.allCases, id: \.self) { kind in
                    Self.cell(label: kind.displayName, palette: palette) {
                        HStack(spacing: 6) {
                            GoatProviderGlyph(kind: kind, size: 18, renderingMode: .monochrome)
                                .foregroundStyle(palette.icon.color)
                            GoatProviderGlyph(kind: kind, size: 18, renderingMode: .brand)
                        }
                    }
                }
            }

            Self.sectionHeader("Channels (3 — Mono + Brand) & Browsers / Surfaces (12 — Mono + Brand)", palette: palette)
            LazyVGrid(columns: gridColumns, spacing: 8) {
                ForEach(GoatChannelKind.allCases, id: \.self) { kind in
                    Self.cell(label: kind.displayName, palette: palette) {
                        HStack(spacing: 6) {
                            GoatChannelGlyph(channel: kind, size: 18, renderingMode: .monochrome)
                                .foregroundStyle(palette.icon.color)
                            GoatChannelGlyph(channel: kind, size: 18, renderingMode: .brand)
                        }
                    }
                }
                ForEach(GoatBrowserAppKind.allCases, id: \.self) { kind in
                    Self.cell(label: kind.displayName, palette: palette) {
                        HStack(spacing: 6) {
                            GoatBrowserAppGlyph(kind: kind, size: 18, renderingMode: .monochrome)
                                .foregroundStyle(palette.icon.color)
                            GoatBrowserAppGlyph(kind: kind, size: 18, renderingMode: .brand)
                        }
                    }
                }
            }

            Self.sectionHeader("Context Chips (15) & MobileBotSvgChips (23)", palette: palette)
            LazyVGrid(columns: gridColumns, spacing: 8) {
                ForEach(GoatContextChipIconKind.allCases, id: \.self) { kind in
                    Self.cell(label: kind.displayName, palette: palette) {
                        GoatContextChipGlyph(kind: kind, size: 18, renderingMode: .monochrome)
                            .foregroundStyle(palette.icon.color)
                    }
                }
                ForEach(GoatBotChipIconKind.allCases, id: \.self) { kind in
                    Self.cell(label: kind.displayName, palette: palette) {
                        GoatBotChipGlyph(kind: kind, size: 18, renderingMode: .monochrome)
                            .foregroundStyle(palette.icon.color)
                    }
                }
            }

            Self.sectionHeader("File & Directory Entries (77 — Mono + Brand Pierre)", palette: palette)
            LazyVGrid(columns: gridColumns, spacing: 8) {
                ForEach(GoatFileEntryKind.allCases, id: \.self) { kind in
                    Self.cell(label: kind.displayName, palette: palette) {
                        HStack(spacing: 6) {
                            GoatFileEntryGlyph(kind: kind, size: 16, renderingMode: .monochrome)
                                .foregroundStyle(palette.icon.color)
                            GoatFileEntryGlyph(kind: kind, size: 16, renderingMode: .brand)
                        }
                    }
                }
            }
        }
        .padding(18)
        .frame(width: 660)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, scheme)
    }

    @MainActor
    private static func sectionHeader(_ text: String, palette: GoatColorPalette) -> some View {
        Text(text)
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(palette.foregroundMuted.color)
    }

    @MainActor
    private static func cell<Content: View>(
        label: String,
        palette: GoatColorPalette,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(spacing: 4) {
            content()
                .frame(height: 22)
            Text(label)
                .font(.system(size: 9, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .truncationMode(.tail)
        }
        .frame(width: 82, height: 42)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}
