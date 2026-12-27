import Foundation

/// Zero-dependency, O(N) single-pass secret redactor compiled into both the main app and
/// `GOAT2NativeNotificationService` extension.
///
/// Defense-in-depth complement to host-side redaction: catches high-confidence credentials, tokens,
/// private keys, secret assignments, and URL userinfo passwords so they are never shown on the
/// lock screen or written to `os_log` / `UserDefaults`. Never claims exhaustive secret detection.
enum PushSecretRedactor {
    struct Result: Sendable, Equatable {
        let text: String
        let redacted: Bool
    }

    static let replacement = "[REDACTED]"

    static func containsSecret(_ text: String) -> Bool {
        redact(text).redacted
    }

    static func redact(_ text: String) -> Result {
        guard text.utf8.count >= 8 else { return Result(text: text, redacted: false) }
        let bytes = Array(text.utf8)
        var spans: [(start: Int, end: Int)] = []
        var index = 0
        while index < bytes.count {
            if bytes[index] == equals {
                let step = scanAssignment(bytes, at: index, after: spans.last?.end ?? 0)
                if let span = step.span { spans.append(span) }
                index = max(step.next, index + 1)
            } else if bytes[index] == colon {
                let span = scanURLUserInfo(bytes, at: index) ?? scanJSONPair(bytes, at: index)
                if let span { spans.append(span) }
                index = max(span?.1 ?? 0, index + 1)
            } else if starts.contains(bytes[index]), let span = scanToken(bytes, at: index) {
                spans.append(span)
                index = span.1
            } else {
                index += 1
            }
        }
        guard !spans.isEmpty else { return Result(text: text, redacted: false) }
        var out = ""
        var cursor = text.startIndex
        for span in spans {
            let start = text.utf8.index(text.startIndex, offsetBy: span.start)
            let end = text.utf8.index(start, offsetBy: span.end - span.start)
            out += text[cursor..<start] + replacement
            cursor = end
        }
        out += text[cursor...]
        return Result(text: out, redacted: true)
    }

    static func redactOptional(_ text: String?) -> (text: String?, redacted: Bool) {
        guard let text else { return (nil, false) }
        let r = redact(text)
        return (r.text, r.redacted)
    }

    // MARK: - Rules

    private struct Rule {
        let prefixes: [[UInt8]]
        let blocksBefore: (UInt8) -> Bool
        let body: (UInt8) -> Bool
        let minimum: Int
        let exact: Bool
        let dotted: Bool
        let skipPrefix: [UInt8]?

        init(_ prefixes: [String], before: @escaping (UInt8) -> Bool, body: @escaping (UInt8) -> Bool,
             _ minimum: Int, exact: Bool = false, dotted: Bool = false, skipPrefix: String? = nil) {
            self.prefixes = prefixes.map { Array($0.utf8) }
            self.blocksBefore = before
            self.body = body
            self.minimum = minimum
            self.exact = exact
            self.dotted = dotted
            self.skipPrefix = skipPrefix.map { Array($0.utf8) }
        }
    }

    private nonisolated(unsafe) static let rules: [Rule] = [
        Rule(["sk-"], before: isToken, body: isToken, 16),
        Rule(["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], before: isWord, body: isAlnum, 20),
        Rule(["github_pat_"], before: isWord, body: isWord, 20),
        Rule(["glpat-", "gldt-", "glrt-", "glcbt-", "gloas-", "glptt-"], before: isToken, body: isToken, 20, dotted: true),
        Rule(["xai-"], before: isToken, body: isToken, 20, skipPrefix: "grok-"),
        Rule(["AIza"], before: isToken, body: isToken, 35),
        Rule(["AQ."], before: isToken, body: isToken, 20),
        Rule(["xoxe.xox", "xox"].flatMap { stem in "abceprs".map { "\(stem)\($0)-" } } + ["xapp-"],
             before: isWord, body: { isAlnum($0) || $0 == dash }, 10),
        Rule(["goat_mcp_", "whpub_"], before: isWord, body: isToken, 20),
        Rule(["AKIA", "ASIA"], before: isAlnum, body: { isDigit($0) || isUpper($0) }, 16, exact: true),
        Rule(["sk_live_", "rk_live_"], before: isWord, body: isAlnum, 20),
        Rule(["hf_", "npm_", "gsk_", "lin_api_"], before: isWord, body: isAlnum, 20),
        Rule(["pypi-"], before: isToken, body: isToken, 20),
        Rule(["pplx-"], before: isToken, body: isAlnum, 20),
    ]

    private static let starts: Set<UInt8> = Set(rules.flatMap { $0.prefixes.map { $0[0] } } + "eyg-Bb".utf8)
    private static let credentialEndings = [
        "token", "apikey", "secret", "secretkey", "password", "passwd", "passphrase", "credential", "credentials",
        "privatekey", "accesskey", "signingkey", "authkey",
    ]

    // MARK: - Scanners

    private static func scanToken(_ bytes: [UInt8], at start: Int) -> (Int, Int)? {
        let before = start > 0 ? bytes[start - 1] : nil
        switch bytes[start] {
        case dash: return scanPEM(bytes, at: start)
        case UInt8(ascii: "B"), UInt8(ascii: "b"): return scanBearer(bytes, at: start, before: before)
        case UInt8(ascii: "e"): return before.map(isToken) == true ? nil : scanJWT(bytes, at: start)
        case UInt8(ascii: "y"): return before.map(isToken) == true ? nil : scanGoogleOAuth(bytes, at: start)
        default: break
        }
        if bytes[start] == UInt8(ascii: "g"), before.map(isToken) != true, hasPrefix(bytes, start, "g2s1.") {
            let first = run(bytes, start + 5, isToken)
            if first > start + 5, first < bytes.count, bytes[first] == dot {
                let second = run(bytes, first + 1, isToken)
                if second > first + 1 { return (start, second) }
            }
            return nil
        }
        for rule in rules {
            if let before, rule.blocksBefore(before) { continue }
            for prefix in rule.prefixes where hasPrefix(bytes, start, prefix) {
                let bodyStart = start + prefix.count
                if let skip = rule.skipPrefix, hasPrefix(bytes, bodyStart, skip) { continue }
                let limit = rule.exact ? min(bytes.count, bodyStart + rule.minimum) : bytes.count
                var end = run(bytes, bodyStart, limit: limit, rule.body)
                guard end - bodyStart >= rule.minimum else { continue }
                if rule.dotted { end = dottedParts(bytes, end) }
                return (start, end)
            }
        }
        return nil
    }

    private static func scanJWT(_ bytes: [UInt8], at start: Int) -> (Int, Int)? {
        guard hasPrefix(bytes, start, "eyJ") else { return nil }
        var ends = [run(bytes, start + 3, isToken)]
        guard ends[0] - start - 3 >= 5 else { return nil }
        var lengths: [Int] = []
        while ends.count < 5, let last = ends.last, last < bytes.count, bytes[last] == dot {
            ends.append(run(bytes, last + 1, isToken))
            lengths.append(ends[ends.count - 1] - last - 1)
        }
        if lengths.count == 4, lengths[1] >= 1, lengths[3] >= 2 { return (start, ends[4]) }
        if lengths.count >= 2, lengths[0] >= 5, lengths[1] >= 5 { return (start, ends[2]) }
        return nil
    }

    private static func scanGoogleOAuth(_ bytes: [UInt8], at start: Int) -> (Int, Int)? {
        guard hasPrefix(bytes, start, "ya29.") else { return nil }
        let bodyStart = start + 5
        let end = run(bytes, bodyStart, isToken)
        if (1...8).contains(end - bodyStart), end < bytes.count, bytes[end] == dot {
            let second = run(bytes, end + 1, isToken)
            if second - end - 1 >= 20 { return (start, dottedParts(bytes, second)) }
        }
        guard end - bodyStart >= 20 else { return nil }
        return (start, dottedParts(bytes, end))
    }

    private static func scanBearer(_ bytes: [UInt8], at start: Int, before: UInt8?) -> (Int, Int)? {
        guard before.map(isWord) != true, hasPrefix(bytes, start, "bearer", ignoringCase: true) else { return nil }
        let valueStart = run(bytes, start + 6, isBlank)
        guard valueStart > start + 6, valueStart < bytes.count else { return nil }
        var end = run(bytes, valueStart) { isToken($0) || "~+/.".utf8.contains($0) }
        guard end - valueStart >= 16 else { return nil }
        end = run(bytes, end) { $0 == equals }
        return (valueStart, end)
    }

    private static func scanPEM(_ bytes: [UInt8], at start: Int) -> (Int, Int)? {
        guard hasPrefix(bytes, start, "-----BEGIN "), let label = pemLabel(bytes, start + 11) else { return nil }
        var index = label
        while index < bytes.count, !(bytes[index] == dash && hasPrefix(bytes, index, "-----")) { index += 1 }
        if hasPrefix(bytes, index, "-----END "), let end = pemLabel(bytes, index + 9) {
            return (start, end)
        }
        // Truncated PEM block without footer: redact through the remainder of the text so raw
        // private key body lines can never leak into notification previews or logs.
        return (start, bytes.count)
    }

    private static func pemLabel(_ bytes: [UInt8], _ start: Int) -> Int? {
        var index = start
        for _ in 0...3 {
            for ending in ["PRIVATE KEY-----", "PRIVATE KEY BLOCK-----"] where hasPrefix(bytes, index, ending) {
                return index + ending.utf8.count
            }
            let end = run(bytes, index, limit: min(bytes.count, index + 16)) { isDigit($0) || isUpper($0) }
            guard end > index, end < bytes.count, bytes[end] == space else { return nil }
            index = end + 1
        }
        return nil
    }

    private static func scanAssignment(_ bytes: [UInt8], at sign: Int, after previousEnd: Int) -> (span: (Int, Int)?, next: Int) {
        let none: ((Int, Int)?, Int) = (nil, sign + 1)
        guard sign > 0, sign + 1 < bytes.count, bytes[sign + 1] != equals, !"=!<>:+".utf8.contains(bytes[sign - 1]) else { return none }
        var nameEnd = sign
        while nameEnd > previousEnd, sign - nameEnd < 8, isBlank(bytes[nameEnd - 1]) { nameEnd -= 1 }
        var nameStart = nameEnd
        while nameStart > previousEnd, nameEnd - nameStart <= 128, isToken(bytes[nameStart - 1]) { nameStart -= 1 }
        guard (1...128).contains(nameEnd - nameStart) else { return none }
        if nameStart > 0, "?&;".utf8.contains(bytes[nameStart - 1]) { return none }
        let raw = String(decoding: bytes[nameStart..<nameEnd], as: UTF8.self)
        var valueStart = run(bytes, sign + 1, isBlank), quote: UInt8?
        guard valueStart < bytes.count else { return none }
        if bytes[valueStart] == 34 || bytes[valueStart] == 39 { quote = bytes[valueStart]; valueStart += 1 }
        func valueEnd(from s: Int, limit: Int) -> Int {
            run(bytes, s, limit: limit) { byte in
                byte != 10 && byte != 13 && (quote.map { byte != $0 } ?? (!isBlank(byte) && byte != 34 && byte != 39 && byte != 96))
            }
        }
        let upper = raw.uppercased()
        if upper.hasPrefix("VITE_") || upper.hasPrefix("NEXT_PUBLIC_") { return (nil, valueEnd(from: valueStart, limit: bytes.count)) }
        if valueStart < bytes.count, starts.contains(bytes[valueStart]), let tokenSpan = scanToken(bytes, at: valueStart) {
            return (tokenSpan, tokenSpan.1)
        }
        let folded = raw.lowercased().filter { $0 != "_" && $0 != "-" }
        guard credentialEndings.contains(where: folded.hasSuffix) else { return none }
        let judged = valueEnd(from: valueStart, limit: min(bytes.count, valueStart + 256))
        guard isLikelySecretValue(bytes[valueStart..<judged], namedLikeAVariable: raw == upper) else { return none }
        let end = valueEnd(from: judged, limit: bytes.count)
        return ((valueStart, end), end)
    }

    private static func scanURLUserInfo(_ bytes: [UInt8], at sign: Int) -> (Int, Int)? {
        guard hasPrefix(bytes, sign, "://"), sign >= 2 else { return nil }
        var scheme = sign
        while scheme > 0, sign - scheme < 32, isAlnum(bytes[scheme - 1]) || "+.-".utf8.contains(bytes[scheme - 1]) { scheme -= 1 }
        guard sign - scheme >= 2, isUpper(bytes[scheme]) || isLower(bytes[scheme]) else { return nil }
        func isPart(_ b: UInt8) -> Bool { b > space && !"/?#@\"'<>`\\,;&()[]{}|".utf8.contains(b) }
        let user = run(bytes, sign + 3, limit: min(bytes.count, sign + 131)) { isPart($0) && $0 != colon }
        guard user < bytes.count, bytes[user] == colon else { return nil }
        let end = run(bytes, user + 1, isPart)
        guard end > user + 1, !"$<%*".utf8.contains(bytes[user + 1]),
              end + 1 < bytes.count, bytes[end] == UInt8(ascii: "@"),
              (isWord(bytes[end + 1]) || ".[-".utf8.contains(bytes[end + 1])) else { return nil }
        return (user + 1, end)
    }

    private static func scanJSONPair(_ bytes: [UInt8], at sign: Int) -> (Int, Int)? {
        func isGap(_ b: UInt8) -> Bool { isBlank(b) || b == 10 || b == 13 }
        var nameEnd = sign
        while nameEnd > 0, sign - nameEnd < 8, isGap(bytes[nameEnd - 1]) { nameEnd -= 1 }
        guard nameEnd > 1, bytes[nameEnd - 1] == 34 else { return nil }
        nameEnd -= 1
        var nameStart = nameEnd
        while nameStart > 0, nameEnd - nameStart <= 128, isToken(bytes[nameStart - 1]) { nameStart -= 1 }
        guard nameEnd > nameStart, nameStart > 0, bytes[nameStart - 1] == 34 else { return nil }
        let raw = String(decoding: bytes[nameStart..<nameEnd], as: UTF8.self)
        let folded = raw.lowercased().filter { $0 != "_" && $0 != "-" }
        guard credentialEndings.contains(where: folded.hasSuffix) else { return nil }
        let quote = run(bytes, sign + 1, limit: min(bytes.count, sign + 9), isGap)
        guard quote + 1 < bytes.count, bytes[quote] == 34 else { return nil }
        let start = quote + 1
        if starts.contains(bytes[start]), let tokenSpan = scanToken(bytes, at: start) { return tokenSpan }
        let judged = run(bytes, start, limit: min(bytes.count, start + 256)) { $0 != 34 && $0 != 10 && $0 != 13 }
        guard isLikelySecretValue(bytes[start..<judged], namedLikeAVariable: true) else { return nil }
        return (start, run(bytes, judged) { $0 != 34 && $0 != 10 && $0 != 13 })
    }

    private static func isLikelySecretValue(_ value: ArraySlice<UInt8>, namedLikeAVariable: Bool) -> Bool {
        guard value.count >= 8, let first = value.first else { return false }
        if "$<{[(*".utf8.contains(first) || value.allSatisfy({ $0 == first }) { return false }
        let text = String(decoding: value.prefix(64), as: UTF8.self).lowercased()
        if ["vault:", "op://", "your", "process.env", "os.environ", "example", "changeme", "[redacted]"].contains(where: text.hasPrefix) {
            return false
        }
        return !value.contains { "(){}<>;".utf8.contains($0) } && (namedLikeAVariable || value.contains(where: isDigit))
    }

    // MARK: - Byte helpers

    private static let equals = UInt8(ascii: "="), colon = UInt8(ascii: ":"), dash = UInt8(ascii: "-"), dot = UInt8(ascii: "."), space = UInt8(ascii: " ")
    private static func isDigit(_ b: UInt8) -> Bool { b >= 48 && b <= 57 }
    private static func isUpper(_ b: UInt8) -> Bool { b >= 65 && b <= 90 }
    private static func isLower(_ b: UInt8) -> Bool { b >= 97 && b <= 122 }
    private static func isAlnum(_ b: UInt8) -> Bool { isDigit(b) || isUpper(b) || isLower(b) }
    private static func isWord(_ b: UInt8) -> Bool { isAlnum(b) || b == 95 }
    private static func isToken(_ b: UInt8) -> Bool { isWord(b) || b == dash }
    private static func isBlank(_ b: UInt8) -> Bool { b == space || b == 9 }

    private static func run(_ bytes: [UInt8], _ start: Int, limit: Int? = nil, _ accepts: (UInt8) -> Bool) -> Int {
        let limit = limit ?? bytes.count
        var i = start
        while i < limit, accepts(bytes[i]) { i += 1 }
        return i
    }

    private static func dottedParts(_ bytes: [UInt8], _ start: Int) -> Int {
        var end = start
        while end < bytes.count, bytes[end] == dot {
            let next = run(bytes, end + 1, isToken)
            guard next > end + 1 else { break }
            end = next
        }
        return end
    }

    private static func hasPrefix(_ bytes: [UInt8], _ start: Int, _ prefix: String, ignoringCase: Bool = false) -> Bool {
        hasPrefix(bytes, start, Array(prefix.utf8), ignoringCase: ignoringCase)
    }

    private static func hasPrefix(_ bytes: [UInt8], _ start: Int, _ prefix: [UInt8], ignoringCase: Bool = false) -> Bool {
        guard start + prefix.count <= bytes.count else { return false }
        for offset in prefix.indices {
            let b = bytes[start + offset]
            guard b == prefix[offset] || (ignoringCase && isUpper(b) && b + 32 == prefix[offset]) else { return false }
        }
        return true
    }
}
