import Foundation

/// Feed-link destinations, separated from the action that presents them.
enum ThreadFeedLink: Equatable {
    case file(path: String, line: Int?)
    case web(URL)
    case unsupported

    private static func matches(_ pattern: String, _ value: String) -> Bool {
        value.range(of: pattern, options: .regularExpression) != nil
    }

    static func classify(_ raw: String) -> Self {
        var value = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.hasPrefix("<"), value.hasSuffix(">") { value = String(value.dropFirst().dropLast()) }
        let webValue = value.hasPrefix("//") ? "https:" + value : value
        if let url = URL(string: webValue), let scheme = url.scheme?.lowercased(),
           (scheme == "http" || scheme == "https"), url.host != nil { return .web(url) }
        guard !value.isEmpty, !value.hasPrefix("#"), !value.hasPrefix("//") else { return .unsupported }
        var path: String
        var hash = ""
        if value.lowercased().hasPrefix("file:"), let components = URLComponents(string: value),
           components.scheme?.lowercased() == "file", !components.percentEncodedPath.isEmpty {
            path = components.percentEncodedPath
            hash = components.percentEncodedFragment.map { "#" + $0 } ?? ""
            if let host = components.host, !host.isEmpty, host.lowercased() != "localhost" {
                path = "\\\\" + host.lowercased() + path.replacingOccurrences(of: "/", with: "\\")
            }
        } else {
            let pieces = value.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
            path = String(pieces[0].split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false)[0])
            if pieces.count > 1 { hash = "#" + pieces[1] }
        }
        path = path.trimmingCharacters(in: .whitespacesAndNewlines)
        path = path.removingPercentEncoding ?? path
        hash = hash.trimmingCharacters(in: .whitespacesAndNewlines)
        hash = hash.removingPercentEncoding ?? hash
        if matches(#"^/[A-Za-z]:[/\\]"#, path) { path.removeFirst() }
        let windows = matches(#"^(?:[A-Za-z]:[/\\]|\\\\)"#, path)
        if !windows, let colon = path.firstIndex(of: ":") {
            let prefix = String(path[..<colon])
            let rest = String(path[path.index(after: colon)...])
            if matches(#"^[A-Za-z][A-Za-z0-9+.-]*$"#, prefix), !matches(#"^\d+(?::\d+|-\d+)?$"#, rest) { return .unsupported }
        }
        let authored = path
        var line: Int?
        let suffix = try? NSRegularExpression(pattern: #":(\d+)(?::\d+|-\d+)?$"#)
        let anchor = try? NSRegularExpression(pattern: #"^#L(\d+)(?:C\d+|-L?\d+)?$"#, options: .caseInsensitive)
        if let match = suffix?.firstMatch(in: path, range: NSRange(path.startIndex..., in: path)),
           let full = Range(match.range, in: path), let digits = Range(match.range(at: 1), in: path) {
            line = Int(path[digits]).flatMap { $0 > 0 ? $0 : nil }
            path = String(path[..<full.lowerBound])
        } else if let match = anchor?.firstMatch(in: hash, range: NSRange(hash.startIndex..., in: hash)),
                  let digits = Range(match.range(at: 1), in: hash) {
            line = Int(hash[digits]).flatMap { $0 > 0 ? $0 : nil }
        }
        guard !path.isEmpty, !matches(#"(?:^|[/\\])(?:\.{3,}|…)(?:[/\\]|$)"#, path) else { return .unsupported }
        let names: Set<String> = ["Makefile", "makefile", "GNUmakefile", "Dockerfile", "Containerfile", "Justfile", "justfile", "Rakefile", "Gemfile", "Procfile", "Brewfile", "Caddyfile", "Vagrantfile", "Jenkinsfile", "Podfile", "Fastfile", "BUILD", "WORKSPACE", "LICENSE", "LICENCE", "COPYING", "NOTICE", "AUTHORS", "CONTRIBUTORS", "CHANGELOG", "README", "CODEOWNERS"]
        let explicit = windows || matches(#"^(?:~/|\.{1,2}/)"#, path)
        let valid: Bool
        if explicit { valid = true }
        else if path.hasPrefix("/") {
            let roots = ["/Users/", "/home/", "/tmp/", "/var/", "/etc/", "/opt/", "/mnt/", "/Volumes/", "/private/", "/root/", "/usr/", "/bin/", "/sbin/", "/lib/", "/lib64/", "/srv/", "/dev/", "/proc/", "/sys/", "/run/", "/boot/", "/media/", "/workspace/", "/workspaces/"]
            let basename = String(authored.split(separator: "/", omittingEmptySubsequences: false).last ?? "")
            valid = roots.contains(where: authored.hasPrefix) || matches(#":\d+(?::\d+|-\d+)?$"#, authored) || names.contains(basename) || matches(#"\.[A-Za-z0-9_-]+$"#, basename)
        } else {
            let segment = #"[\p{L}\p{M}\p{N}._$+@()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+@()\[\]-]+)*"#
            let name = #"[\p{L}\p{M}\p{N}._$+()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+()\[\]-]+)*\.[\p{L}\p{M}\p{N}_-]+"#
            valid = names.contains(path) || matches("^(?:" + segment + "/)+(?:" + segment + #"(?::\d+(?::\d+|-\d+)?)?)?$"#, authored) || matches("^" + name + "$", path)
        }
        return valid ? .file(path: path, line: line) : .unsupported
    }
}
