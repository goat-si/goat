import Foundation

/// Finds keys in composer text. The token rules follow packages/secret-redaction/rules.json (the set the web composer uses),
/// plus Google's `AQ.` keys, which that file does not list yet.
///
/// One forward pass over the UTF-8 bytes, without regular expressions. A failed rule looks at no more than its own
/// minimum length, so long hostile text cannot make a paste slow.
enum ComposerSecretScanner {
    struct Match: Sendable, Equatable {
        let ruleID: String
        /// The secret value only, without the name or the quotes around it.
        let range: Range<String.Index>
        let suggestedName: String
    }

    static func matches(in text: String) -> [Match] { scan(text, unfinished: false) }

    static func containsSecret(_ text: String) -> Bool { !matches(in: text).isEmpty }

    static func replacingSecrets(in text: String, with name: (Match) -> String) -> String {
        replacing(matches(in: text), in: text, with: name)
    }

    /// The text a draft may store. It also hides a key that is still being typed.
    static func redactedForStorage(_ text: String) -> String {
        replacing(scan(text, unfinished: true), in: text) { $0.suggestedName }
    }

    /// A key pasted where its name belongs.
    static func looksLikeSecret(_ name: String) -> Bool {
        if !scan(name, unfinished: true).isEmpty { return true }
        guard name.utf8.count >= 32 else { return false }
        return name.utf8.contains(where: isDigit) && name.utf8.contains(where: isUpper) && name.utf8.contains(where: isLower)
    }

    static func isValidName(_ name: String) -> Bool {
        guard (1...128).contains(name.utf8.count), let first = name.utf8.first, !isDigit(first) else { return false }
        return name.utf8.allSatisfy(isWord) && !looksLikeSecret(name)
    }

    private static func replacing(_ matches: [Match], in text: String, with name: (Match) -> String) -> String {
        guard !matches.isEmpty else { return text }
        var result = "", cursor = text.startIndex
        for match in matches {
            result += text[cursor..<match.range.lowerBound] + name(match)
            cursor = match.range.upperBound
        }
        return result + text[cursor...]
    }

    // MARK: - Rules

    private struct Rule {
        let id: String
        let name: String
        let prefixes: [[UInt8]]
        /// A byte that must not come right before the prefix.
        let blocksBefore: (UInt8) -> Bool
        let body: (UInt8) -> Bool
        let minimum: Int
        var exact = false
        /// More parts of the same alphabet may follow after dots.
        var dotted = false

        init(_ id: String, _ name: String, _ prefixes: [String], before: @escaping (UInt8) -> Bool,
             body: @escaping (UInt8) -> Bool, _ minimum: Int, exact: Bool = false, dotted: Bool = false) {
            self.id = id
            self.name = name
            self.prefixes = prefixes.map { Array($0.utf8) }
            blocksBefore = before
            self.body = body
            self.minimum = minimum
            self.exact = exact
            self.dotted = dotted
        }
    }

    private nonisolated(unsafe) static let rules: [Rule] = [
        Rule("openai-style-key", "API_KEY", ["sk-"], before: isToken, body: isToken, 16),
        Rule("github-token", "GITHUB_TOKEN", ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], before: isWord, body: isAlnum, 20),
        Rule("github-pat", "GITHUB_PAT", ["github_pat_"], before: isWord, body: isWord, 20),
        Rule("gitlab-token", "GITLAB_TOKEN", ["glpat-", "gldt-", "glrt-", "glcbt-", "gloas-", "glptt-"], before: isToken, body: isToken, 20, dotted: true),
        Rule("xai-api-key", "XAI_API_KEY", ["xai-"], before: isToken, body: isToken, 20),
        Rule("google-api-key", "GOOGLE_API_KEY", ["AIza"], before: isToken, body: isToken, 35),
        Rule("google-aq-key", "GOOGLE_API_KEY", ["AQ."], before: isToken, body: isToken, 20),
        Rule("slack-token", "SLACK_TOKEN", ["xoxe.xox", "xox"].flatMap { stem in "abceprs".map { "\(stem)\($0)-" } } + ["xapp-"],
             before: isWord, body: { isAlnum($0) || $0 == dash }, 10),
        Rule("goat-mcp-token", "GOAT_MCP_TOKEN", ["goat_mcp_"], before: isWord, body: isToken, 20),
        Rule("goat-public-webhook-token", "GOAT_WEBHOOK_TOKEN", ["whpub_"], before: isWord, body: isToken, 20),
        Rule("aws-access-key", "AWS_ACCESS_KEY", ["AKIA", "ASIA"], before: isAlnum, body: { isDigit($0) || isUpper($0) }, 16, exact: true),
        Rule("stripe-key", "STRIPE_KEY", ["sk_live_", "rk_live_"], before: isWord, body: isAlnum, 20),
        Rule("huggingface-token", "HF_TOKEN", ["hf_"], before: isWord, body: isAlnum, 20),
        Rule("npm-token", "NPM_TOKEN", ["npm_"], before: isWord, body: isAlnum, 20),
        Rule("pypi-token", "PYPI_TOKEN", ["pypi-"], before: isToken, body: isToken, 20),
        Rule("groq-api-key", "GROQ_API_KEY", ["gsk_"], before: isWord, body: isAlnum, 20),
        Rule("perplexity-api-key", "PERPLEXITY_API_KEY", ["pplx-"], before: isToken, body: isAlnum, 20),
        Rule("linear-api-key", "LINEAR_API_KEY", ["lin_api_"], before: isWord, body: isAlnum, 20),
    ]

    /// First bytes a token can start with, so that plain text costs one lookup per byte.
    private static let starts: Set<UInt8> = Set(rules.flatMap { $0.prefixes.map { $0[0] } } + "eyg-Bb".utf8)

    private static let unfinishedMinimum = 6

    // MARK: - Scan

    private struct Found { let id: String; let name: String; let start: Int; let end: Int }

    private static func scan(_ text: String, unfinished: Bool) -> [Match] {
        guard text.utf8.count >= 8 else { return [] }
        let bytes = Array(text.utf8)
        var found: [Found] = [], index = 0
        while index < bytes.count {
            if bytes[index] == equals {
                let step = assignment(bytes, at: index, after: found.last?.end ?? 0, unfinished: unfinished)
                if let match = step.match { found.append(match) }
                index = max(step.next, index + 1)
            } else if bytes[index] == colon {
                let match = userInfo(bytes, at: index, unfinished: unfinished) ?? jsonPair(bytes, at: index, unfinished: unfinished)
                if let match { found.append(match) }
                index = max(match?.end ?? 0, index + 1)
            } else if starts.contains(bytes[index]), let match = token(bytes, at: index, unfinished: unfinished) {
                found.append(match)
                index = match.end
            } else {
                index += 1
            }
        }
        var used: [String: Int] = [:]
        return found.map { item in
            let count = (used[item.name] ?? 0) + 1
            used[item.name] = count
            let start = text.utf8.index(text.startIndex, offsetBy: item.start)
            return Match(
                ruleID: item.id, range: start..<text.utf8.index(start, offsetBy: item.end - item.start),
                suggestedName: count == 1 ? item.name : "\(item.name)_\(count)"
            )
        }
    }

    private static func token(_ bytes: [UInt8], at start: Int, unfinished: Bool) -> Found? {
        let before = start > 0 ? bytes[start - 1] : nil
        switch bytes[start] {
        case dash: return privateKey(bytes, at: start)
        case UInt8(ascii: "B"), UInt8(ascii: "b"): return bearer(bytes, at: start, before: before)
        case UInt8(ascii: "e"): return before.map(isToken) == true ? nil : jwt(bytes, at: start, unfinished: unfinished)
        case UInt8(ascii: "y"): return before.map(isToken) == true ? nil : googleOAuth(bytes, at: start, unfinished: unfinished)
        default: break
        }
        if bytes[start] == UInt8(ascii: "g"), before.map(isToken) != true, hasPrefix(bytes, start, "g2s1.") {
            let first = run(bytes, start + 5, isToken)
            if first > start + 5, first < bytes.count, bytes[first] == dot {
                let second = run(bytes, first + 1, isToken)
                if second > first + 1 { return Found(id: "goat-share-token", name: "GOAT_SHARE_TOKEN", start: start, end: second) }
            }
            if unfinished, first - start - 5 >= unfinishedMinimum {
                return Found(id: "goat-share-token", name: "GOAT_SHARE_TOKEN", start: start, end: first)
            }
            return nil
        }
        for rule in rules {
            if let before, rule.blocksBefore(before) { continue }
            for prefix in rule.prefixes where hasPrefix(bytes, start, prefix) {
                let bodyStart = start + prefix.count
                // xai-grok-4 is a model. Real keys have no word there.
                if rule.id == "xai-api-key", hasPrefix(bytes, bodyStart, "grok-") { continue }
                let limit = rule.exact ? min(bytes.count, bodyStart + rule.minimum) : bytes.count
                var end = run(bytes, bodyStart, limit: limit, rule.body)
                if end - bodyStart < rule.minimum {
                    guard unfinished, end - bodyStart >= unfinishedMinimum, looksRandom(bytes[bodyStart..<end]) else { continue }
                }
                if rule.dotted { end = dottedParts(bytes, end) }
                return Found(id: rule.id, name: rule.name, start: start, end: end)
            }
        }
        return nil
    }

    /// Three parts, or the five of an encrypted token.
    private static func jwt(_ bytes: [UInt8], at start: Int, unfinished: Bool) -> Found? {
        guard hasPrefix(bytes, start, "eyJ") else { return nil }
        var ends = [run(bytes, start + 3, isToken)]
        guard ends[0] - start - 3 >= 5 else { return nil }
        var lengths = [Int]()
        while ends.count < 5, let last = ends.last, last < bytes.count, bytes[last] == dot {
            ends.append(run(bytes, last + 1, isToken))
            lengths.append(ends[ends.count - 1] - last - 1)
        }
        if lengths.count == 4, lengths[1] >= 1, lengths[3] >= 2 {
            return Found(id: "jwt", name: "JWT_TOKEN", start: start, end: ends[4])
        }
        if lengths.count >= 2, lengths[0] >= 5, lengths[1] >= 5 {
            return Found(id: "jwt", name: "JWT_TOKEN", start: start, end: ends[2])
        }
        return unfinished ? Found(id: "jwt", name: "JWT_TOKEN", start: start, end: ends[ends.count - 1]) : nil
    }

    /// `ya29.` may have one short part before the long one.
    private static func googleOAuth(_ bytes: [UInt8], at start: Int, unfinished: Bool) -> Found? {
        guard hasPrefix(bytes, start, "ya29.") else { return nil }
        let bodyStart = start + 5, minimum = unfinished ? unfinishedMinimum : 20
        var end = run(bytes, bodyStart, isToken)
        if (1...8).contains(end - bodyStart), end < bytes.count, bytes[end] == dot {
            let second = run(bytes, end + 1, isToken)
            if second - end - 1 >= minimum { return Found(id: "google-oauth-token", name: "GOOGLE_OAUTH_TOKEN", start: start, end: dottedParts(bytes, second)) }
        }
        guard end - bodyStart >= minimum else { return nil }
        end = dottedParts(bytes, end)
        return Found(id: "google-oauth-token", name: "GOOGLE_OAUTH_TOKEN", start: start, end: end)
    }

    /// The value after `Bearer`. A token with its own rule keeps that rule's name.
    private static func bearer(_ bytes: [UInt8], at start: Int, before: UInt8?) -> Found? {
        guard before.map(isWord) != true, hasPrefix(bytes, start, "bearer", ignoringCase: true) else { return nil }
        let valueStart = run(bytes, start + 6, isBlank)
        guard valueStart > start + 6, valueStart < bytes.count else { return nil }
        if bytes[valueStart] != UInt8(ascii: "b"), bytes[valueStart] != UInt8(ascii: "B"), starts.contains(bytes[valueStart]),
           let match = token(bytes, at: valueStart, unfinished: false) { return match }
        var end = run(bytes, valueStart) { isToken($0) || "~+/.".utf8.contains($0) }
        guard end - valueStart >= 16 else { return nil }
        end = run(bytes, end) { $0 == equals }
        return Found(id: "bearer-auth", name: "BEARER_TOKEN", start: valueStart, end: end)
    }

    // MARK: PEM

    private static func privateKey(_ bytes: [UInt8], at start: Int) -> Found? {
        guard hasPrefix(bytes, start, "-----BEGIN "), let label = pemLabel(bytes, start + 11) else { return nil }
        // The body stops at the next dashes, so repeated headers never read the same bytes twice.
        var index = label, lineStart = label, keyLines = label
        while index < bytes.count, !(bytes[index] == dash && hasPrefix(bytes, index, "-----")) { index += 1 }
        if hasPrefix(bytes, index, "-----END "), let end = pemLabel(bytes, index + 9), isKeyBody(bytes[label..<index]) {
            return Found(id: "pem-private-key-block", name: "PRIVATE_KEY", start: start, end: end)
        }
        // A cut off key: the header and the full lines under it.
        while lineStart < index {
            let textStart = run(bytes, lineStart) { isBlank($0) || $0 == 10 || $0 == 13 }
            let textEnd = run(bytes, textStart, isBase64)
            guard textStart > lineStart, textEnd - textStart >= 32 else { break }
            keyLines = textEnd
            lineStart = textEnd
        }
        return Found(id: "pem-private-key-header", name: "PRIVATE_KEY", start: start, end: keyLines)
    }

    /// The end of `RSA PRIVATE KEY-----`, with up to three words before PRIVATE.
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

    private static func isKeyBody(_ body: ArraySlice<UInt8>) -> Bool {
        let text = String(decoding: body, as: UTF8.self)
            .replacingOccurrences(of: "\\r", with: "\n").replacingOccurrences(of: "\\n", with: "\n")
        let headers = ["Proc-Type:", "DEK-Info:", "Version:", "Hash:", "Charset:", "Comment:"]
        return text.split(whereSeparator: \.isNewline).allSatisfy { line in
            let line = line.drop { $0 == " " || $0 == "\t" }
            return headers.contains(where: line.hasPrefix) || line.utf8.allSatisfy { isBase64($0) || isBlank($0) }
        }
    }

    // MARK: Assignments

    private static let credentialEndings = [
        "token", "apikey", "secret", "secretkey", "password", "passwd", "passphrase", "credential", "credentials",
        "privatekey", "accesskey", "signingkey", "authkey",
    ]

    /// `KEY=value`. The name comes from the text, so the chip reads like the person's own variable.
    private static func assignment(_ bytes: [UInt8], at sign: Int, after previousEnd: Int, unfinished: Bool) -> (match: Found?, next: Int) {
        let nothing: (Found?, Int) = (nil, sign + 1)
        guard sign > 0, sign + 1 < bytes.count, bytes[sign + 1] != equals, !"=!<>:+".utf8.contains(bytes[sign - 1]) else { return nothing }
        var nameEnd = sign
        while nameEnd > previousEnd, sign - nameEnd < 8, isBlank(bytes[nameEnd - 1]) { nameEnd -= 1 }
        var nameStart = nameEnd
        while nameStart > previousEnd, nameEnd - nameStart <= 128, isToken(bytes[nameStart - 1]) { nameStart -= 1 }
        guard (1...128).contains(nameEnd - nameStart) else { return nothing }
        // A query parameter belongs to its link.
        if nameStart > 0, "?&;".utf8.contains(bytes[nameStart - 1]) { return nothing }
        let raw = String(decoding: bytes[nameStart..<nameEnd], as: UTF8.self)

        var valueStart = run(bytes, sign + 1, isBlank), quote: UInt8?
        guard valueStart < bytes.count else { return nothing }
        if bytes[valueStart] == 34 || bytes[valueStart] == 39 {
            quote = bytes[valueStart]
            valueStart += 1
        }
        func valueEnd(from start: Int, limit: Int) -> Int {
            run(bytes, start, limit: limit) { byte in
                byte != 10 && byte != 13 && (quote.map { byte != $0 } ?? (!isBlank(byte) && byte != 34 && byte != 39 && byte != 96))
            }
        }
        let upper = raw.uppercased()
        if upper.hasPrefix("VITE_") || upper.hasPrefix("NEXT_PUBLIC_") { return (nil, valueEnd(from: valueStart, limit: bytes.count)) }

        let name = raw.replacingOccurrences(of: "-", with: "_")
        let ownName = isValidName(name) ? name : nil
        if valueStart < bytes.count, starts.contains(bytes[valueStart]), let match = token(bytes, at: valueStart, unfinished: unfinished) {
            return (Found(id: match.id, name: ownName ?? match.name, start: match.start, end: match.end), match.end)
        }
        let folded = raw.lowercased().filter { $0 != "_" && $0 != "-" }
        guard let ownName, credentialEndings.contains(where: folded.hasSuffix) else { return nothing }
        // The start of the value decides. The rest is read only when it is skipped afterwards, so no byte is read again per sign.
        let judged = valueEnd(from: valueStart, limit: min(bytes.count, valueStart + 256))
        guard isLikelyValue(bytes[valueStart..<judged], namedLikeAVariable: raw == upper) else { return nothing }
        let end = valueEnd(from: judged, limit: bytes.count)
        return (Found(id: "secret-assignment", name: ownName, start: valueStart, end: end), end)
    }

    /// The password in `scheme://user:password@host`.
    private static func userInfo(_ bytes: [UInt8], at sign: Int, unfinished: Bool) -> Found? {
        guard hasPrefix(bytes, sign, "://"), sign >= 2 else { return nil }
        var scheme = sign
        while scheme > 0, sign - scheme < 32, isAlnum(bytes[scheme - 1]) || "+.-".utf8.contains(bytes[scheme - 1]) { scheme -= 1 }
        guard sign - scheme >= 2, isUpper(bytes[scheme]) || isLower(bytes[scheme]) else { return nil }
        func isPart(_ byte: UInt8) -> Bool { byte > space && !"/?#@\"'<>`\\,;&()[]{}|".utf8.contains(byte) }
        let user = run(bytes, sign + 3, limit: min(bytes.count, sign + 131)) { isPart($0) && $0 != colon }
        guard user < bytes.count, bytes[user] == colon else { return nil }
        let end = run(bytes, user + 1, isPart)
        // Variables and placeholders are not passwords.
        guard end > user + 1, !"$<%*".utf8.contains(bytes[user + 1]) else { return nil }
        // Still being typed: the text ends before the host. Up to five digits are a port, also with a full stop or Hangul after them.
        let digits = run(bytes, user + 1, limit: end, isDigit)
        let isPort = digits > user + 1 && digits - user <= 6 && (digits == end || ".!:*~".utf8.contains(bytes[digits]))
        let isCut = unfinished && end + 1 >= bytes.count && end - user > unfinishedMinimum && !isPort && bytes[(user + 1)..<end].allSatisfy { $0 < 128 }
        guard isCut || (end + 1 < bytes.count && bytes[end] == UInt8(ascii: "@")
            && (isWord(bytes[end + 1]) || ".[-".utf8.contains(bytes[end + 1]))) else { return nil }
        return Found(id: "url-userinfo", name: "URL_PASSWORD", start: user + 1, end: end)
    }

    /// The value of `"apiKey": "value"`.
    private static func jsonPair(_ bytes: [UInt8], at sign: Int, unfinished: Bool) -> Found? {
        func isGap(_ byte: UInt8) -> Bool { isBlank(byte) || byte == 10 || byte == 13 }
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
        let start = quote + 1, name = raw.replacingOccurrences(of: "-", with: "_"), ownName = isValidName(name) ? name : nil
        if starts.contains(bytes[start]), let match = token(bytes, at: start, unfinished: unfinished) {
            return Found(id: match.id, name: ownName ?? match.name, start: match.start, end: match.end)
        }
        func isValue(_ byte: UInt8) -> Bool { byte != 34 && byte != 10 && byte != 13 }
        let judged = run(bytes, start, limit: min(bytes.count, start + 256), isValue)
        guard isLikelyValue(bytes[start..<judged], namedLikeAVariable: true) else { return nil }
        return Found(id: "json-secret-pair", name: ownName ?? "SECRET", start: start, end: run(bytes, judged, isValue))
    }

    private static func isLikelyValue(_ value: ArraySlice<UInt8>, namedLikeAVariable: Bool) -> Bool {
        guard value.count >= 8, let first = value.first else { return false }
        // Variables, placeholders and references are not values.
        if "$<{[(*".utf8.contains(first) || value.allSatisfy({ $0 == first }) { return false }
        let text = String(decoding: value.prefix(64), as: UTF8.self).lowercased()
        if ["vault:", "op://", "your", "process.env", "os.environ", "example", "changeme"].contains(where: text.hasPrefix) { return false }
        // In code, `token = getToken()` is not a key.
        return !value.contains { "(){}<>;".utf8.contains($0) } && (namedLikeAVariable || value.contains(where: isDigit))
    }

    // MARK: - Bytes

    /// Words such as `npm_config` or `pypi-server2` are not the start of a key.
    private static func looksRandom(_ body: ArraySlice<UInt8>) -> Bool {
        body.split(whereSeparator: { !isAlnum($0) }).contains { part in
            part.count >= unfinishedMinimum
                && ((part.contains(where: isUpper) && part.contains(where: isLower)) || part.filter(isDigit).count >= 2)
        }
    }

    private static let equals = UInt8(ascii: "="), colon = UInt8(ascii: ":"), dash = UInt8(ascii: "-"), dot = UInt8(ascii: "."), space = UInt8(ascii: " ")

    private static func isDigit(_ byte: UInt8) -> Bool { byte >= 48 && byte <= 57 }
    private static func isUpper(_ byte: UInt8) -> Bool { byte >= 65 && byte <= 90 }
    private static func isLower(_ byte: UInt8) -> Bool { byte >= 97 && byte <= 122 }
    private static func isAlnum(_ byte: UInt8) -> Bool { isDigit(byte) || isUpper(byte) || isLower(byte) }
    private static func isWord(_ byte: UInt8) -> Bool { isAlnum(byte) || byte == 95 }
    private static func isToken(_ byte: UInt8) -> Bool { isWord(byte) || byte == dash }
    private static func isBlank(_ byte: UInt8) -> Bool { byte == space || byte == 9 }
    private static func isBase64(_ byte: UInt8) -> Bool { isAlnum(byte) || byte == 43 || byte == 47 || byte == equals }

    private static func run(_ bytes: [UInt8], _ start: Int, limit: Int? = nil, _ accepts: (UInt8) -> Bool) -> Int {
        let limit = limit ?? bytes.count
        var index = start
        while index < limit, accepts(bytes[index]) { index += 1 }
        return index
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
            let byte = bytes[start + offset]
            guard byte == prefix[offset] || (ignoringCase && isUpper(byte) && byte + 32 == prefix[offset]) else { return false }
        }
        return true
    }
}
