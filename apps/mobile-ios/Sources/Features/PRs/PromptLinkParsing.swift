import Foundation

// Wave 12E-iOS prompt link helpers: prompt sanitizing, repository and pull request forms, and
// URLSearchParams-compatible query parsing (origin/goat2 packages/shared/src/promptLinks.ts).

func readPrompt(_ params: SearchParams) -> Result<LinkedPrompt?, PromptLinkError> {
    guard params.contains("prompt"), let raw = params.first("prompt") else {
        return .success(nil)
    }
    // URLSearchParams length is UTF-16 units, counted before hidden characters are removed.
    if raw.utf16.count > PromptLinksResolver.maxPromptLength {
        return .failure(.promptTooLong)
    }
    let prompt = PromptLinksResolver.sanitize(raw)
    if prompt.text.isEmpty, prompt.hiddenCharacters > 0 {
        return .failure(.promptOnlyHidden)
    }
    return .success(prompt.text.isEmpty ? nil : prompt)
}

extension PromptLinkError {
    static var promptTooLong: Self { Self(promptTooLongMessage()) }
    static var promptOnlyHidden: Self {
        Self("This prompt had only hidden characters, so it may be malicious. GOAT did not open it.")
    }
}

func promptTooLongMessage() -> GoatL10nSourceText {
    let digits = String(PromptLinksResolver.maxPromptLength)
    var grouped = ""
    for (index, character) in digits.enumerated() {
        if index > 0, (digits.count - index).isMultiple(of: 3) {
            grouped.append(",")
        }
        grouped.append(character)
    }
    return "This prompt is longer than \(grouped) characters, so GOAT did not open it."
}

func optionalParam(_ params: SearchParams, _ key: String) -> String? {
    guard let raw = params.first(key) else { return nil }
    let trimmed = jsTrim(raw)
    return trimmed.isEmpty ? nil : trimmed
}

func normalizePromptNewlines(_ raw: String) -> [Unicode.Scalar] {
    let scalars = Array(raw.unicodeScalars)
    var output: [Unicode.Scalar] = []
    output.reserveCapacity(scalars.count)
    var index = 0
    while index < scalars.count {
        let scalar = scalars[index]
        if scalar == "\r" {
            output.append("\n")
            index += index + 1 < scalars.count && scalars[index + 1] == "\n" ? 2 : 1
            continue
        }
        if scalar.value == 0x2028 || scalar.value == 0x2029 {
            output.append("\n")
        } else {
            output.append(scalar)
        }
        index += 1
    }
    return output
}

func isHiddenScalar(_ value: UInt32) -> Bool {
    switch value {
    case 0x00...0x08, 0x0B, 0x0C, 0x0E...0x1F, 0x7F...0x9F:
        return true
    case 0xAD, 0x34F, 0x61C, 0x115F, 0x1160, 0x17B4, 0x17B5, 0x200B, 0x200C, 0x200E, 0x200F, 0x3164, 0xFEFF, 0xFFA0:
        return true
    case 0x180B...0x180F, 0x202A...0x202E, 0x2060...0x206F, 0xFE00...0xFE0D, 0xFFF0...0xFFFB:
        return true
    case 0x1BCA0...0x1BCA3, 0x1D173...0x1D17A, 0xE0000...0xE0FFF:
        return true
    default:
        return false
    }
}

func isEmojiPart(_ value: UInt32) -> Bool {
    (0x1F000...0x1FAFF).contains(value) || (0x2190...0x2BFF).contains(value) || value == 0xFE0F
}

func isJSWhitespace(_ scalar: Unicode.Scalar) -> Bool {
    switch scalar.value {
    case 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x20, 0xA0, 0x1680, 0x2028, 0x2029, 0x202F, 0x205F, 0x3000, 0xFEFF:
        return true
    case 0x2000...0x200A:
        return true
    default:
        return false
    }
}

func isForbiddenURLScalar(_ scalar: Unicode.Scalar) -> Bool {
    scalar.value <= 0x1F || scalar.value == 0x7F || isJSWhitespace(scalar)
}

func jsTrim(_ value: String) -> String {
    let scalars = Array(value.unicodeScalars)
    var start = 0
    var end = scalars.count
    while start < end, isJSWhitespace(scalars[start]) { start += 1 }
    while end > start, isJSWhitespace(scalars[end - 1]) { end -= 1 }
    if start == 0, end == scalars.count { return value }
    return String(String.UnicodeScalarView(scalars[start..<end]))
}

func isASCIIAlpha(_ scalar: Unicode.Scalar) -> Bool {
    (65...90).contains(scalar.value) || (97...122).contains(scalar.value)
}

func isASCIIAlnum(_ scalar: Unicode.Scalar) -> Bool {
    isASCIIAlpha(scalar) || isASCIIDigit(scalar)
}

func isASCIIDigit(_ scalar: Unicode.Scalar) -> Bool {
    (48...57).contains(scalar.value)
}

func isASCIIDigit(_ character: Character) -> Bool {
    character.unicodeScalars.count == 1 && isASCIIDigit(character.unicodeScalars[character.unicodeScalars.startIndex])
}

func isAppScheme(_ scheme: String) -> Bool {
    let rest: Substring
    if scheme.hasPrefix("t3code") {
        rest = scheme.dropFirst(6)
    } else if scheme.hasPrefix("goat2") {
        rest = scheme.dropFirst(5)
    } else if scheme.hasPrefix("goat") {
        rest = scheme.dropFirst(4)
    } else {
        return false
    }
    if rest.isEmpty { return true }
    guard rest.first == "-" else { return false }
    let suffix = rest.dropFirst()
    return !suffix.isEmpty && suffix.allSatisfy { character in
        guard character.unicodeScalars.count == 1, let scalar = character.unicodeScalars.first else { return false }
        return (97...122).contains(scalar.value)
    }
}

struct NameParts {
    let owner: String
    let name: String
}

func repositoryOf(owner: String, name: String) -> PromptLinkRepository? {
    let trimmedName = name.lowercased().hasSuffix(".git") ? String(name.dropLast(4)) : name
    guard isOwner(owner), isRepoName(trimmedName), !isAllDots(trimmedName) else { return nil }
    return PromptLinkRepository(owner: owner, name: trimmedName)
}

func isOwner(_ value: String) -> Bool {
    let scalars = Array(value.unicodeScalars)
    guard (1...39).contains(scalars.count), let first = scalars.first, isASCIIAlnum(first) else { return false }
    return scalars.dropFirst().allSatisfy { isASCIIAlnum($0) || $0 == "-" }
}

func isRepoName(_ value: String) -> Bool {
    let scalars = Array(value.unicodeScalars)
    guard (1...100).contains(scalars.count) else { return false }
    return scalars.allSatisfy { isASCIIAlnum($0) || $0 == "." || $0 == "_" || $0 == "-" }
}

func isAllDots(_ value: String) -> Bool {
    !value.isEmpty && value.unicodeScalars.allSatisfy { $0 == "." }
}

func consumeCI(_ value: String, _ prefix: String) -> String? {
    guard value.count >= prefix.count else { return nil }
    guard value.prefix(prefix.count).lowercased() == prefix.lowercased() else { return nil }
    return String(value.dropFirst(prefix.count))
}

func gitHubPath(_ value: String) -> String? {
    var rest = value
    if let next = consumeCI(rest, "https://") {
        rest = next
    } else if let next = consumeCI(rest, "http://") {
        rest = next
    } else {
        return nil
    }
    if let next = consumeCI(rest, "www.") { rest = next }
    return consumeCI(rest, "github.com/")
}

func gitHubRepoParts(_ value: String) -> NameParts? {
    guard var path = gitHubPath(value) else { return nil }
    if path.hasSuffix("/") { path.removeLast() }
    let parts = path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
    guard parts.count == 2, !parts[0].isEmpty, !parts[1].isEmpty else { return nil }
    guard !parts[0].contains("?"), !parts[0].contains("#"), !parts[1].contains("?"), !parts[1].contains("#") else {
        return nil
    }
    return NameParts(owner: parts[0], name: parts[1])
}

func shortRepoParts(_ value: String) -> NameParts? {
    let parts = value.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
    guard parts.count == 2, !parts[0].isEmpty, !parts[1].isEmpty else { return nil }
    guard !containsJSWhitespace(parts[0]), !containsJSWhitespace(parts[1]) else { return nil }
    return NameParts(owner: parts[0], name: parts[1])
}

func containsJSWhitespace(_ value: String) -> Bool {
    value.unicodeScalars.contains(where: isJSWhitespace)
}

func safePositiveInteger(_ digits: String) -> Int? {
    guard !digits.isEmpty, digits.allSatisfy(isASCIIDigit) else { return nil }
    let significant = digits.drop(while: { $0 == "0" })
    if significant.isEmpty || significant.count > 16 { return nil }
    if significant.count == 16, String(significant) > "9007199254740991" { return nil }
    return Int(significant)
}

func gitHubPullRequest(_ value: String) -> PromptLinkPullRequest? {
    guard let path = gitHubPath(value) else { return nil }
    let parts = path.split(separator: "/", maxSplits: 3, omittingEmptySubsequences: false).map(String.init)
    guard parts.count == 4, parts[2].lowercased() == "pull" else { return nil }
    let tail = parts[3]
    var index = tail.startIndex
    while index < tail.endIndex, isASCIIDigit(tail[index]) {
        index = tail.index(after: index)
    }
    guard let number = safePositiveInteger(String(tail[..<index])),
          let repository = repositoryOf(owner: parts[0], name: parts[1]) else { return nil }
    if index < tail.endIndex {
        let marker = tail[index]
        guard marker == "/" || marker == "?" || marker == "#" else { return nil }
    }
    return PromptLinkPullRequest(repository: repository, number: number)
}

func shortPullRequest(_ value: String) -> PromptLinkPullRequest? {
    guard let slash = value.firstIndex(of: "/") else { return nil }
    let owner = String(value[..<slash])
    let rest = value[value.index(after: slash)...]
    guard let separator = rest.firstIndex(where: { $0 == "/" || $0 == "#" }) else { return nil }
    let name = String(rest[..<separator])
    let digits = String(rest[rest.index(after: separator)...])
    guard !owner.isEmpty, !name.isEmpty, !owner.contains("#"), !name.contains("#"), !name.contains("/") else { return nil }
    guard !containsJSWhitespace(owner), !containsJSWhitespace(name) else { return nil }
    guard let number = safePositiveInteger(digits), let repository = repositoryOf(owner: owner, name: name) else {
        return nil
    }
    return PromptLinkPullRequest(repository: repository, number: number)
}

struct ThreadSegments {
    let environment: String
    let thread: String
}

func threadSegments(_ pathname: String) -> ThreadSegments? {
    guard pathname.hasPrefix("/") else { return nil }
    var parts = pathname.dropFirst().split(separator: "/", omittingEmptySubsequences: false).map(String.init)
    if parts.last == "" { parts.removeLast() }
    guard parts.count == 2, !parts[0].isEmpty, !parts[1].isEmpty else { return nil }
    return ThreadSegments(environment: parts[0], thread: parts[1])
}

func splitRoute(_ path: String) -> (path: String, query: String) {
    guard let query = path.firstIndex(of: "?") else { return (path, "") }
    return (String(path[..<query]), String(path[query...]))
}

struct SearchParams {
    private var pairs: [(String, String)] = []

    init() {}

    init(_ query: String) {
        var text = query
        if text.hasPrefix("?") { text.removeFirst() }
        guard !text.isEmpty else { return }
        for part in text.split(separator: "&", omittingEmptySubsequences: false) {
            if part.isEmpty { continue }
            let item = String(part)
            let keyRaw: String
            let valueRaw: String
            if let equals = item.firstIndex(of: "=") {
                keyRaw = String(item[..<equals])
                valueRaw = String(item[item.index(after: equals)...])
            } else {
                keyRaw = item
                valueRaw = ""
            }
            pairs.append((
                percentDecode(keyRaw.replacingOccurrences(of: "+", with: " ")),
                percentDecode(valueRaw.replacingOccurrences(of: "+", with: " "))
            ))
        }
    }

    func contains(_ key: String) -> Bool { pairs.contains { $0.0 == key } }

    func first(_ key: String) -> String? { pairs.first { $0.0 == key }?.1 }

    mutating func set(_ key: String, _ value: String) {
        var seen = false
        var updated: [(String, String)] = []
        for pair in pairs {
            if pair.0 == key {
                if !seen {
                    updated.append((key, value))
                    seen = true
                }
            } else {
                updated.append(pair)
            }
        }
        if !seen { updated.append((key, value)) }
        pairs = updated
    }

    mutating func removeAll(named key: String) {
        pairs.removeAll { $0.0 == key }
    }

    func serialized() -> String {
        pairs.map { formEncode($0.0) + "=" + formEncode($0.1) }.joined(separator: "&")
    }
}

func formEncode(_ value: String) -> String {
    var encoded = ""
    for byte in value.utf8 {
        if isFormUnreserved(byte) {
            encoded.append(Character(Unicode.Scalar(byte)))
        } else if byte == 0x20 {
            encoded.append("+")
        } else {
            encoded.append(percentByte(byte))
        }
    }
    return encoded
}

func isFormUnreserved(_ byte: UInt8) -> Bool {
    (byte >= 48 && byte <= 57) || (byte >= 65 && byte <= 90) || (byte >= 97 && byte <= 122)
        || byte == 0x2A || byte == 0x2D || byte == 0x2E || byte == 0x5F
}

func percentByte(_ byte: UInt8) -> String {
    let digits = Array("0123456789ABCDEF")
    return "%" + String(digits[Int(byte >> 4)]) + String(digits[Int(byte & 0x0F)])
}

func percentDecode(_ value: String) -> String {
    let scalars = Array(value.unicodeScalars)
    var bytes: [UInt8] = []
    var index = 0
    while index < scalars.count {
        if scalars[index] == "%", index + 2 < scalars.count,
           let high = hexValue(scalars[index + 1]), let low = hexValue(scalars[index + 2]) {
            bytes.append((high << 4) | low)
            index += 3
            continue
        }
        bytes.append(contentsOf: String(scalars[index]).utf8)
        index += 1
    }
    return decodeUTF8(bytes)
}

func hexValue(_ scalar: Unicode.Scalar) -> UInt8? {
    switch scalar.value {
    case 48...57: return UInt8(scalar.value - 48)
    case 65...70: return UInt8(scalar.value - 55)
    case 97...102: return UInt8(scalar.value - 87)
    default: return nil
    }
}

func decodeUTF8(_ bytes: [UInt8]) -> String {
    var output: [Unicode.Scalar] = []
    var index = 0
    let replacement = Unicode.Scalar(0xFFFD)!
    while index < bytes.count {
        let byte = bytes[index]
        if byte <= 0x7F {
            output.append(Unicode.Scalar(byte))
            index += 1
            continue
        }
        let needed: Int
        let minimum: UInt8
        let maximum: UInt8
        let start: UInt32
        if (0xC2...0xDF).contains(byte) {
            needed = 2
            minimum = 0x80
            maximum = 0xBF
            start = UInt32(byte & 0x1F)
        } else if (0xE0...0xEF).contains(byte) {
            needed = 3
            minimum = byte == 0xE0 ? 0xA0 : 0x80
            maximum = byte == 0xED ? 0x9F : 0xBF
            start = UInt32(byte & 0x0F)
        } else if (0xF0...0xF4).contains(byte) {
            needed = 4
            minimum = byte == 0xF0 ? 0x90 : 0x80
            maximum = byte == 0xF4 ? 0x8F : 0xBF
            start = UInt32(byte & 0x07)
        } else {
            output.append(replacement)
            index += 1
            continue
        }
        if index + needed > bytes.count {
            output.append(replacement)
            break
        }
        var value = start
        var offset = 1
        var accepted = true
        while offset < needed {
            let next = bytes[index + offset]
            let lower = offset == 1 ? minimum : UInt8(0x80)
            let upper = offset == 1 ? maximum : UInt8(0xBF)
            if next < lower || next > upper {
                accepted = false
                break
            }
            value = (value << 6) | UInt32(next & 0x3F)
            offset += 1
        }
        if !accepted {
            output.append(replacement)
            index += offset
            continue
        }
        output.append(Unicode.Scalar(value) ?? replacement)
        index += needed
    }
    return String(String.UnicodeScalarView(output))
}
