import Foundation

// Wave 12E-iOS prompt link helpers: the WHATWG URL subset that appPath and safeExternalURL read
// (origin/goat2 packages/shared/src/parseUrl.ts, packages/goat2-client/src/safeHttpUrl.ts).

struct ParsedLink {
    let scheme: String
    let username: String
    let password: String
    let hostname: String
    let port: Int?
    let pathname: String
    let query: String?
    let fragment: String?

    var isHTTP: Bool { scheme == "http" || scheme == "https" }

    var host: String {
        guard let port else { return hostname }
        return hostname + ":" + String(port)
    }

    var origin: String {
        guard isHTTP, !hostname.isEmpty else { return "null" }
        return scheme + "://" + host
    }

    var originWithCredentials: String {
        var prefix = scheme + "://"
        if !username.isEmpty || !password.isEmpty {
            prefix += username
            if !password.isEmpty { prefix += ":" + password }
            prefix += "@"
        }
        return prefix + host
    }

    var search: String {
        guard let query, !query.isEmpty else { return "" }
        return "?" + query
    }

    var href: String {
        var value = originWithCredentials + pathname
        if let query { value += "?" + query }
        if let fragment { value += "#" + fragment }
        return value
    }

    init?(_ raw: String) {
        let scalars = Array(raw.unicodeScalars)
        guard let first = scalars.first, isASCIIAlpha(first) else { return nil }
        var index = 1
        while index < scalars.count, isSchemeScalar(scalars[index]) { index += 1 }
        guard index < scalars.count, scalars[index] == ":" else { return nil }
        let scheme = String(String.UnicodeScalarView(scalars[..<index])).lowercased()
        index += 1
        let special = scheme == "http" || scheme == "https" || scheme == "file" || scheme == "ws" || scheme == "wss"
        var username = ""
        var password = ""
        var hostname = ""
        var port: Int?
        if index + 1 < scalars.count, scalars[index] == "/", scalars[index + 1] == "/" {
            index += 2
            let authorityStart = index
            while index < scalars.count {
                let scalar = scalars[index]
                if scalar == "/" || scalar == "?" || scalar == "#" || (special && scalar == "\\") { break }
                index += 1
            }
            guard let authority = parseAuthority(String(String.UnicodeScalarView(scalars[authorityStart..<index])), special: special) else {
                return nil
            }
            username = authority.username
            password = authority.password
            hostname = authority.hostname
            port = authority.port
            if scheme == "http", port == 80 { port = nil }
            if scheme == "https", port == 443 { port = nil }
        }
        var path: [Unicode.Scalar] = []
        while index < scalars.count, scalars[index] != "?", scalars[index] != "#" {
            path.append(special && scalars[index] == "\\" ? "/" : scalars[index])
            index += 1
        }
        let pathname = special
            ? normalizeSpecialPath(String(String.UnicodeScalarView(path)))
            : String(String.UnicodeScalarView(path))
        var query: String?
        if index < scalars.count, scalars[index] == "?" {
            index += 1
            let start = index
            while index < scalars.count, scalars[index] != "#" { index += 1 }
            query = String(String.UnicodeScalarView(scalars[start..<index]))
        }
        var fragment: String?
        if index < scalars.count, scalars[index] == "#" {
            fragment = String(String.UnicodeScalarView(scalars[(index + 1)...]))
        }
        self.scheme = scheme
        self.username = username
        self.password = password
        self.hostname = hostname
        self.port = port
        self.pathname = pathname
        self.query = query
        self.fragment = fragment
    }
}

func isSchemeScalar(_ scalar: Unicode.Scalar) -> Bool {
    isASCIIAlnum(scalar) || scalar == "+" || scalar == "-" || scalar == "."
}

struct Authority {
    let username: String
    let password: String
    let hostname: String
    let port: Int?
}

func parseAuthority(_ authority: String, special: Bool) -> Authority? {
    let userinfo: String
    let hostport: String
    if let at = authority.lastIndex(of: "@") {
        userinfo = String(authority[..<at])
        hostport = String(authority[authority.index(after: at)...])
    } else {
        userinfo = ""
        hostport = authority
    }
    let username: String
    let password: String
    if let colon = userinfo.firstIndex(of: ":") {
        username = String(userinfo[..<colon])
        password = String(userinfo[userinfo.index(after: colon)...])
    } else {
        username = userinfo
        password = ""
    }
    if hostport.hasPrefix("[") {
        guard let end = hostport.firstIndex(of: "]") else { return nil }
        let hostname = String(hostport[...end])
        let after = hostport[hostport.index(after: end)...]
        if after.isEmpty { return Authority(username: username, password: password, hostname: hostname, port: nil) }
        guard after.hasPrefix(":") else { return nil }
        let portText = String(after.dropFirst())
        if portText.isEmpty { return Authority(username: username, password: password, hostname: hostname, port: nil) }
        guard let port = parsePort(portText) else { return nil }
        return Authority(username: username, password: password, hostname: hostname, port: port)
    }
    if let colon = hostport.lastIndex(of: ":") {
        let hostname = special ? String(hostport[..<colon]).lowercased() : String(hostport[..<colon])
        let portText = String(hostport[hostport.index(after: colon)...])
        if portText.isEmpty { return Authority(username: username, password: password, hostname: hostname, port: nil) }
        guard let port = parsePort(portText) else { return nil }
        return Authority(username: username, password: password, hostname: hostname, port: port)
    }
    let hostname = special ? hostport.lowercased() : hostport
    return Authority(username: username, password: password, hostname: hostname, port: nil)
}

func parsePort(_ text: String) -> Int? {
    var value = 0
    guard !text.isEmpty else { return nil }
    for scalar in text.unicodeScalars {
        guard isASCIIDigit(scalar) else { return nil }
        value = value * 10 + Int(scalar.value - 48)
        if value > 65535 { return nil }
    }
    return value
}

func normalizeSpecialPath(_ path: String) -> String {
    if path.isEmpty { return "/" }
    let segments = path.split(separator: "/", omittingEmptySubsequences: false).map(String.init)
    var output: [String] = []
    for (index, segment) in segments.enumerated() {
        if index == 0, segment.isEmpty { continue }
        switch dotSegment(segment) {
        case .dot:
            continue
        case .dotDot:
            if !output.isEmpty { output.removeLast() }
        case .literal:
            output.append(segment)
        }
    }
    return "/" + output.joined(separator: "/")
}

enum DotSegment { case dot, dotDot, literal }

func dotSegment(_ segment: String) -> DotSegment {
    let decoded = segment.replacingOccurrences(of: "%2e", with: ".", options: [.caseInsensitive])
    if decoded == "." { return .dot }
    if decoded == ".." { return .dotDot }
    return .literal
}
