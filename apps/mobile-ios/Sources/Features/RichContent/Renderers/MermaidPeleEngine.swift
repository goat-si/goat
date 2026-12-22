import Foundation
import JavaScriptCore
import os

// MARK: - MermaidPeleEngine
//
// Offline synchronous Mermaid -> SVG engine powered by `pele 1.8.0` running inside
// Apple's built-in `JavaScriptCore` (`JSContext`) with zero DOM and zero network access.
//
// Third-party attribution:
//   Pele 1.8.0 — https://github.com/obsidianmd/pele
//   MIT License, Copyright (c) 2026 kepano
//   Bundled verbatim at `Sources/Resources/pele-mermaid-1.8.0.js.txt`.

/// Successful SVG output produced by `pele 1.8.0`.
public struct MermaidPeleRenderedDiagram: Sendable, Equatable {
    public let svg: String
    public let width: Double
    public let height: Double
    public let diagramType: MermaidDiagramType
    public let mermaidType: String

    public init(
        svg: String,
        width: Double,
        height: Double,
        diagramType: MermaidDiagramType,
        mermaidType: String
    ) {
        self.svg = svg
        self.width = width
        self.height = height
        self.diagramType = diagramType
        self.mermaidType = mermaidType
    }
}

/// Outcome of rendering a Mermaid source block through `MermaidPeleEngine`.
public enum MermaidPeleRenderResult: Sendable, Equatable {
    case ready(MermaidPeleRenderedDiagram)
    case error(String)
}

// MARK: - Bounded LRU Cache (RN `mermaidDiagrams.ts` Parity: 64 diagrams / 8 MiB)

/// Bounded LRU cache matching RN `apps/mobile/src/native/mermaidDiagrams.ts`
/// (`DIAGRAM_CACHE_LIMIT = 64`, `DIAGRAM_CACHE_BYTES = 8 * 1024 * 1024`, UTF-16 byte accounting).
public struct MermaidPeleCache: Sendable {
    public static let defaultMaxEntries: Int = 64
    public static let defaultMaxBytes: Int = 8 * 1024 * 1024

    private struct Entry: Sendable {
        let result: MermaidPeleRenderResult
        let byteCost: Int
    }

    public let maxEntries: Int
    public let maxBytes: Int

    private var entries: [String: Entry] = [:]
    private var lruOrder: [String] = []
    public private(set) var totalBytes: Int = 0

    public var count: Int { entries.count }

    public init(
        maxEntries: Int = MermaidPeleCache.defaultMaxEntries,
        maxBytes: Int = MermaidPeleCache.defaultMaxBytes
    ) {
        self.maxEntries = max(1, maxEntries)
        self.maxBytes = max(1, maxBytes)
    }

    public mutating func get(_ key: String) -> MermaidPeleRenderResult? {
        guard let entry = entries[key] else { return nil }
        touch(key)
        return entry.result
    }

    public mutating func set(_ key: String, result: MermaidPeleRenderResult) {
        if let existing = entries.removeValue(forKey: key) {
            totalBytes -= existing.byteCost
            lruOrder.removeAll { $0 == key }
        }

        let cost: Int
        switch result {
        case .ready(let diagram):
            cost = diagram.svg.utf16.count * 2
        case .error:
            cost = 0
        }

        // Never allow a single oversized diagram to violate the total byte cap.
        guard cost <= maxBytes else { return }

        while lruOrder.count >= maxEntries || (totalBytes + cost > maxBytes && !lruOrder.isEmpty) {
            evictOldest()
        }

        entries[key] = Entry(result: result, byteCost: cost)
        lruOrder.append(key)
        totalBytes += cost
    }

    public mutating func removeAll() {
        entries.removeAll()
        lruOrder.removeAll()
        totalBytes = 0
    }

    private mutating func touch(_ key: String) {
        if let index = lruOrder.firstIndex(of: key) {
            lruOrder.remove(at: index)
            lruOrder.append(key)
        }
    }

    private mutating func evictOldest() {
        guard !lruOrder.isEmpty else { return }
        let oldest = lruOrder.removeFirst()
        if let removed = entries.removeValue(forKey: oldest) {
            totalBytes -= removed.byteCost
        }
    }
}

// MARK: - Thread-Safe JavaScriptCore Engine

/// Thread-safe offline Mermaid renderer backed by Apple's `JavaScriptCore` and bundled `pele 1.8.0`.
///
/// - `JSContext` is created lazily and strictly confined to a single dedicated serial `DispatchQueue`.
/// - Cache reads use `OSAllocatedUnfairLock` so scroll-back hits return in O(1) without blocking `@MainActor`.
/// - Enforces RN parity bounds: 50,000-character source cap, 64-entry / 8 MiB LRU cache,
///   `{ links: false, images: false, autoDirection: false }`.
public final class MermaidPeleEngine: @unchecked Sendable {
    public static let shared = MermaidPeleEngine()

    public static let maxSourceCharacters: Int = 50_000
    public static let bundledResourceName: String = "pele-mermaid-1.8.0.js"
    public static let bundledResourceExtension: String = "txt"

    private static let loaderErrorPrefix = "The diagram renderer failed to load"
    private static let textWidthResetInterval = 64

    private let bundle: Bundle
    private let renderQueue: DispatchQueue
    private let cacheLock: OSAllocatedUnfairLock<MermaidPeleCache>

    // Strictly confined to `renderQueue`.
    private var jsContext: JSContext?
    private var renderFunction: JSValue?
    private var rendersSinceTextCacheReset: Int = 0

    public init(
        bundle: Bundle? = nil,
        maxEntries: Int = MermaidPeleCache.defaultMaxEntries,
        maxBytes: Int = MermaidPeleCache.defaultMaxBytes
    ) {
        self.bundle = bundle ?? .module
        self.renderQueue = DispatchQueue(
            label: "si.goat.goat2.mermaid.pele.\(UUID().uuidString)",
            qos: .userInitiated
        )
        self.cacheLock = OSAllocatedUnfairLock(
            initialState: MermaidPeleCache(maxEntries: maxEntries, maxBytes: maxBytes)
        )
    }

    /// Resolves the bundled `pele 1.8.0` script URL from `Bundle.module` (or an injected test bundle).
    public static func bundledPeleScriptURL(in bundle: Bundle? = nil) -> URL? {
        let target = bundle ?? .module
        return target.url(forResource: bundledResourceName, withExtension: bundledResourceExtension)
            ?? target.url(forResource: "pele-mermaid-1.8.0", withExtension: "js.txt")
    }

    /// Non-blocking O(1) cache lookup for already-rendered diagrams.
    public func cachedResult(for rawSource: String) -> MermaidPeleRenderResult? {
        guard let normalized = normalizeSource(rawSource) else { return nil }
        return cacheLock.withLock { $0.get(normalized) }
    }

    public func cacheStats() -> (count: Int, totalBytes: Int) {
        cacheLock.withLock { ($0.count, $0.totalBytes) }
    }

    public func clearCache() {
        cacheLock.withLock { $0.removeAll() }
    }

    /// Asynchronously renders a Mermaid source block off the main actor.
    public func render(_ rawSource: String) async -> MermaidPeleRenderResult {
        switch validateSource(rawSource) {
        case .failure(let message):
            return .error(message)
        case .success(let normalized):
            if let cached = cacheLock.withLock({ $0.get(normalized) }) {
                return cached
            }
            return await withCheckedContinuation { continuation in
                renderQueue.async { [self] in
                    let result = self.renderNormalizedOnQueue(normalized)
                    continuation.resume(returning: result)
                }
            }
        }
    }

    /// Synchronously renders a Mermaid source block on the dedicated serial JS queue.
    public func renderSync(_ rawSource: String) -> MermaidPeleRenderResult {
        switch validateSource(rawSource) {
        case .failure(let message):
            return .error(message)
        case .success(let normalized):
            if let cached = cacheLock.withLock({ $0.get(normalized) }) {
                return cached
            }
            return renderQueue.sync {
                renderNormalizedOnQueue(normalized)
            }
        }
    }

    // MARK: - Validation

    private enum SourceValidation {
        case success(String)
        case failure(String)
    }

    private func normalizeSource(_ rawSource: String) -> String? {
        guard rawSource.utf8.count <= Self.maxSourceCharacters * 4 else { return nil }
        let trimmed = rawSource.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= Self.maxSourceCharacters else { return nil }
        return trimmed
    }

    private func validateSource(_ rawSource: String) -> SourceValidation {
        if rawSource.utf8.count > Self.maxSourceCharacters * 4 {
            return .failure("Diagram source exceeds the \(Self.maxSourceCharacters) character limit.")
        }
        let trimmed = rawSource.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            return .failure("Empty Mermaid diagram.")
        }
        if trimmed.count > Self.maxSourceCharacters {
            return .failure("Diagram source exceeds the \(Self.maxSourceCharacters) character limit.")
        }
        return .success(trimmed)
    }

    // MARK: - JavaScriptCore Execution (Serial Queue Only)

    private func renderNormalizedOnQueue(_ normalized: String) -> MermaidPeleRenderResult {
        if let cached = cacheLock.withLock({ $0.get(normalized) }) {
            return cached
        }

        guard let renderFn = ensureRenderFunctionOnQueue() else {
            // Loader failures are never cached so a subsequent attempt can recover (RN parity).
            return .error("\(Self.loaderErrorPrefix).")
        }

        let outcome = renderFn.call(withArguments: [normalized])
        rendersSinceTextCacheReset += 1
        if rendersSinceTextCacheReset >= Self.textWidthResetInterval {
            rendersSinceTextCacheReset = 0
            jsContext?.evaluateScript("if (typeof pele !== 'undefined' && typeof pele.forgetTextWidths === 'function') { pele.forgetTextWidths(); }")
        }

        let result: MermaidPeleRenderResult
        if let dict = outcome?.toDictionary() as? [String: Any],
           let ok = dict["ok"] as? Bool {
            if ok,
               let svg = dict["svg"] as? String,
               svg.contains("<svg"),
               let widthNum = dict["width"] as? NSNumber,
               let heightNum = dict["height"] as? NSNumber {
                let width = widthNum.doubleValue
                let height = heightNum.doubleValue
                if width.isFinite, width > 0, height.isFinite, height > 0 {
                    let typeString = (dict["type"] as? String) ?? ""
                    let mermaidType = (dict["mermaidType"] as? String) ?? typeString
                    let detected = MermaidDiagramType(peleType: typeString)
                    let finalType = detected != .unknown ? detected : MermaidDiagramType.detect(from: normalized)
                    result = .ready(
                        MermaidPeleRenderedDiagram(
                            svg: svg,
                            width: width,
                            height: height,
                            diagramType: finalType,
                            mermaidType: mermaidType
                        )
                    )
                } else {
                    result = .error("The diagram rendered with invalid dimensions.")
                }
            } else {
                let message = (dict["error"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                result = .error((message?.isEmpty == false) ? message! : "The diagram could not be rendered.")
            }
        } else {
            result = .error("The diagram could not be rendered.")
        }

        cacheLock.withLock { $0.set(normalized, result: result) }
        return result
    }

    private func ensureRenderFunctionOnQueue() -> JSValue? {
        if let renderFunction, !renderFunction.isUndefined, !renderFunction.isNull {
            return renderFunction
        }

        guard let scriptURL = Self.bundledPeleScriptURL(in: bundle),
              let scriptSource = try? String(contentsOf: scriptURL, encoding: .utf8),
              !scriptSource.isEmpty else {
            return nil
        }

        guard let vm = JSVirtualMachine(),
              let context = JSContext(virtualMachine: vm) else {
            return nil
        }

        var loadException: String?
        context.exceptionHandler = { ctx, exception in
            loadException = exception?.toString()
            ctx?.exception = nil
        }

        context.evaluateScript(scriptSource, withSourceURL: scriptURL)
        guard loadException == nil else {
            return nil
        }

        let wrapperScript = """
        function __goatPeleRender(source) {
          try {
            if (typeof pele === 'undefined' || typeof pele.render !== 'function') {
              return { ok: false, error: 'The diagram renderer failed to load.' };
            }
            var rendered = pele.render(String(source), {
              links: false,
              images: false,
              autoDirection: false
            });
            return {
              ok: true,
              svg: String(rendered.svg || ''),
              width: Number(rendered.width || 0),
              height: Number(rendered.height || 0),
              type: String(rendered.type || ''),
              mermaidType: String(rendered.mermaidType || '')
            };
          } catch (error) {
            var message = (error && error.message)
              ? String(error.message)
              : 'The diagram could not be rendered.';
            return { ok: false, error: message };
          }
        }
        """
        context.evaluateScript(wrapperScript)
        guard loadException == nil,
              let fn = context.objectForKeyedSubscript("__goatPeleRender"),
              !fn.isUndefined,
              !fn.isNull else {
            return nil
        }

        // Runtime exception guard: never allow an uncaught exception to poison subsequent renders.
        context.exceptionHandler = { ctx, _ in
            ctx?.exception = nil
        }

        self.jsContext = context
        self.renderFunction = fn
        return fn
    }

    // MARK: - RN `mermaidSvg.ts` Theme Variable Substitution

    private static let rootSvgTagRegex = try? NSRegularExpression(pattern: #"^<svg\b[^>]*>"#)
    private static let styleAttrRegex = try? NSRegularExpression(pattern: #"\sstyle="([^"]*)""#)
    private static let cssVarRegex = try? NSRegularExpression(
        pattern: #"var\((--[\w-]+)(?:,\s*((?:[^()]|\([^()]*\))*))?\)"#
    )
    private static let fontSizePxRegex = try? NSRegularExpression(pattern: #"(\d+(?:\.\d+)?)px"#)
    private static let trailingPxRegex = try? NSRegularExpression(pattern: #"^(-?[\d.]+)px$"#)
    private static let svgAttrValueRegex = try? NSRegularExpression(pattern: #"(\s[\w:-]+=")([^"]*)""#)
    private static let viewBoxAttrRegex = try? NSRegularExpression(pattern: #"\sviewBox="([^"]*)""#)
    private static let validAttrNameRegex = try? NSRegularExpression(pattern: #"^[A-Za-z_][\w:-]*$"#)

    /// Applies `GoatColorPalette` theme tokens using exact RN `apps/mobile/src/lib/mermaidSvg.ts` semantics.
    public static func themedSVG(_ svg: String, palette: GoatColorPalette) -> String {
        mermaidSvgForNative(svg, theme: MermaidThemeVariables.variables(for: palette))
    }

    /// Resolves Pele CSS custom properties (`--pele-*` and internal `--_*`) and inline `style="..."`
    /// geometry declarations directly into SVG attributes, preserving literal text labels untouched.
    public static func mermaidSvgForNative(_ svg: String, theme: [String: String]) -> String {
        guard let rootRegex = rootSvgTagRegex,
              let rootMatch = rootRegex.firstMatch(in: svg, range: NSRange(svg.startIndex..., in: svg)),
              let rootRange = Range(rootMatch.range, in: svg) else {
            return svg
        }

        let sanitizedTheme = theme.mapValues { sanitizeThemeTokenValue($0) }
        let rootTag = String(svg[rootRange])
        let declared = extractRootStyleDeclarations(from: rootTag)

        func resolve(_ value: String, depth: Int = 0) -> String {
            guard depth <= 8, let varRegex = cssVarRegex else { return value }
            let nsRange = NSRange(value.startIndex..., in: value)
            let matches = varRegex.matches(in: value, range: nsRange)
            guard !matches.isEmpty else { return value }

            var output = ""
            var cursor = value.startIndex
            for match in matches {
                guard let fullRange = Range(match.range, in: value),
                      let nameRange = Range(match.range(at: 1), in: value) else {
                    continue
                }
                output.append(contentsOf: value[cursor..<fullRange.lowerBound])
                let varName = String(value[nameRange])
                let fallback: String? = if match.range(at: 2).location != NSNotFound,
                                           let fbRange = Range(match.range(at: 2), in: value) {
                    String(value[fbRange])
                } else {
                    nil
                }
                let replacement = sanitizedTheme[varName] ?? declared[varName] ?? fallback ?? ""
                output.append(resolve(replacement, depth: depth + 1))
                cursor = fullRange.upperBound
            }
            output.append(contentsOf: value[cursor..<value.endIndex])
            return output
        }

        let fontDeclaration = declared["font"] ?? ""
        let fontSize: String = {
            guard let regex = fontSizePxRegex,
                  let match = regex.firstMatch(in: fontDeclaration, range: NSRange(fontDeclaration.startIndex..., in: fontDeclaration)),
                  let range = Range(match.range(at: 1), in: fontDeclaration) else {
                return "16"
            }
            return String(fontDeclaration[range])
        }()

        let rawFontFamily = declared["font-family"] ?? sanitizedTheme["--pele-font"] ?? "sans-serif"
        let fontFamily = escapeXMLAttributeValue(resolve(rawFontFamily).replacingOccurrences(of: "\"", with: "'"))

        var strippedRoot = rootTag
        if let styleRegex = styleAttrRegex {
            strippedRoot = styleRegex.stringByReplacingMatches(
                in: strippedRoot,
                range: NSRange(strippedRoot.startIndex..., in: strippedRoot),
                withTemplate: ""
            )
        }
        var resolvedRoot = resolveAttributes(in: strippedRoot, resolver: { resolve($0) })
        var rootInjected = #" font-family="\#(fontFamily)" font-size="\#(fontSize)""#
        if let rawColor = declared["color"] {
            let resolvedColor = escapeXMLAttributeValue(resolve(rawColor))
            if !resolvedColor.isEmpty {
                rootInjected += #" color="\#(resolvedColor)""#
            }
        }
        if resolvedRoot.hasSuffix("/>") {
            resolvedRoot.removeLast(2)
            resolvedRoot.append(rootInjected)
            resolvedRoot.append("/>")
        } else if resolvedRoot.hasSuffix(">") {
            resolvedRoot.removeLast()
            resolvedRoot.append(rootInjected)
            resolvedRoot.append(">")
        }

        let rawBody = String(svg[rootRange.upperBound...])
        let expandedBody = expandStyleAttributes(in: rawBody, resolver: { resolve($0) })
        // Attribute values only: a diagram label's text can itself read `var(--...)`.
        let resolvedBody = resolveAttributes(in: expandedBody, resolver: { resolve($0) })
        return resolvedRoot + resolvedBody
    }

    /// Fills the diagram's `viewBox` with a solid background rect, matching RN `mermaidSvg.ts:44-52`.
    public static func withDiagramBackground(_ svg: String, color: String) -> String {
        guard let rootRegex = rootSvgTagRegex,
              let rootMatch = rootRegex.firstMatch(in: svg, range: NSRange(svg.startIndex..., in: svg)),
              let rootRange = Range(rootMatch.range, in: svg),
              let vbRegex = viewBoxAttrRegex else {
            return svg
        }
        let rootTag = String(svg[rootRange])
        guard let vbMatch = vbRegex.firstMatch(in: rootTag, range: NSRange(rootTag.startIndex..., in: rootTag)),
              let vbRange = Range(vbMatch.range(at: 1), in: rootTag) else {
            return svg
        }
        let box = rootTag[vbRange]
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .split(whereSeparator: { $0.isWhitespace || $0 == "," })
            .map(String.init)
        guard box.count == 4 else { return svg }
        let safeColor = escapeXMLAttributeValue(sanitizeThemeTokenValue(color))
        let rect = #"<rect x="\#(box[0])" y="\#(box[1])" width="\#(box[2])" height="\#(box[3])" fill="\#(safeColor)"/>"#
        return rootTag + rect + svg[rootRange.upperBound...]
    }

    private static func extractRootStyleDeclarations(from rootTag: String) -> [String: String] {
        guard let styleRegex = styleAttrRegex,
              let match = styleRegex.firstMatch(in: rootTag, range: NSRange(rootTag.startIndex..., in: rootTag)),
              let range = Range(match.range(at: 1), in: rootTag) else {
            return [:]
        }
        return parseStyleDeclarations(String(rootTag[range]))
    }

    private static func parseStyleDeclarations(_ style: String) -> [String: String] {
        var result: [String: String] = [:]
        for declaration in style.split(separator: ";") {
            guard let colon = declaration.firstIndex(of: ":") else { continue }
            let name = declaration[..<colon].trimmingCharacters(in: .whitespacesAndNewlines)
            let value = declaration[declaration.index(after: colon)...].trimmingCharacters(in: .whitespacesAndNewlines)
            if !name.isEmpty {
                result[name] = value
            }
        }
        return result
    }

    private static func expandStyleAttributes(in body: String, resolver: (String) -> String) -> String {
        guard let styleRegex = styleAttrRegex else { return body }
        let matches = styleRegex.matches(in: body, range: NSRange(body.startIndex..., in: body))
        guard !matches.isEmpty else { return body }

        var output = ""
        var cursor = body.startIndex
        for match in matches {
            guard let fullRange = Range(match.range, in: body),
                  let valueRange = Range(match.range(at: 1), in: body) else {
                continue
            }
            output.append(contentsOf: body[cursor..<fullRange.lowerBound])
            let styleString = String(body[valueRange])
            for declaration in styleString.split(separator: ";") {
                guard let colon = declaration.firstIndex(of: ":") else { continue }
                let name = declaration[..<colon].trimmingCharacters(in: .whitespacesAndNewlines)
                let rawValue = declaration[declaration.index(after: colon)...].trimmingCharacters(in: .whitespacesAndNewlines)
                let lowerName = name.lowercased()
                guard !name.isEmpty,
                      !name.hasPrefix("--"),
                      !lowerName.hasPrefix("on"),
                      lowerName != "href",
                      lowerName != "xlink:href",
                      isValidAttributeName(name) else { continue }
                var resolved = resolver(rawValue)
                if let pxRegex = trailingPxRegex,
                   let pxMatch = pxRegex.firstMatch(in: resolved, range: NSRange(resolved.startIndex..., in: resolved)),
                   let numRange = Range(pxMatch.range(at: 1), in: resolved) {
                    resolved = String(resolved[numRange])
                }
                output.append(" \(name)=\"\(escapeXMLAttributeValue(resolved))\"")
            }
            cursor = fullRange.upperBound
        }
        output.append(contentsOf: body[cursor..<body.endIndex])
        return output
    }

    private static func resolveAttributes(in fragment: String, resolver: (String) -> String) -> String {
        guard let attrRegex = svgAttrValueRegex else { return fragment }
        let matches = attrRegex.matches(in: fragment, range: NSRange(fragment.startIndex..., in: fragment))
        guard !matches.isEmpty else { return fragment }

        var output = ""
        var cursor = fragment.startIndex
        for match in matches {
            guard let fullRange = Range(match.range, in: fragment),
                  let prefixRange = Range(match.range(at: 1), in: fragment),
                  let valueRange = Range(match.range(at: 2), in: fragment) else {
                continue
            }
            output.append(contentsOf: fragment[cursor..<fullRange.lowerBound])
            let prefix = fragment[prefixRange]
            let rawValue = String(fragment[valueRange])
            let resolved = rawValue.contains("var(") ? escapeXMLAttributeValue(resolver(rawValue)) : rawValue
            output.append(contentsOf: prefix)
            output.append(resolved)
            output.append("\"")
            cursor = fullRange.upperBound
        }
        output.append(contentsOf: fragment[cursor..<fragment.endIndex])
        return output
    }

    private static func isValidAttributeName(_ name: String) -> Bool {
        guard let regex = validAttrNameRegex else { return false }
        return regex.firstMatch(in: name, range: NSRange(name.startIndex..., in: name)) != nil
    }

    /// Strips CSS-breaking characters (`;{}<>`) from theme token values before resolution while
    /// preserving quotes so `font-family` can convert `"` to `'` (RN `mermaidSvg.ts:18` parity).
    private static func sanitizeThemeTokenValue(_ value: String) -> String {
        LiveHtmlSecurityPolicy.sanitizeCSSValue(value)
    }

    /// Escapes XML attribute delimiters once at emit time without stripping `;` from XML entities.
    private static func escapeXMLAttributeValue(_ value: String) -> String {
        value
            .replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "<", with: "&lt;")
            .replacingOccurrences(of: ">", with: "&gt;")
    }
}
