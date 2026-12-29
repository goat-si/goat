import Foundation

/// Pure `human_approval/1` card projection, safe origin extraction, secret redaction,
/// and BiDi control isolation mirroring `crates/goat2-client-core/src/domains/agent_approvals/human_approval.rs`.
enum HumanApprovalProjection {
    private static let secretLabelParts = [
        "authorization", "bearer", "cookie", "token", "secret", "password", "passwd",
        "api_key", "apikey", "private_key", "credential", "jwt", "session_id", "otp",
    ]
    private static let secretPatterns: [NSRegularExpression] = [
        #"(?i)\bBearer\s+[A-Za-z0-9._\-+/=]{8,}"#,
        #"(?i)\b(?:password|passwd|secret|api[_-]?key|token)\s*=\s*[^\s&;,)""']+"#,
        #"\bsk-[A-Za-z0-9_\-]{12,}"#,
        #"\bghp_[A-Za-z0-9]{12,}"#,
        #"\bgithub_pat_[A-Za-z0-9_]{20,}"#,
        #"\bglpat-[A-Za-z0-9_\-]{16,}"#,
        #"\bxox[baprs]-[A-Za-z0-9\-]{10,}"#,
        #"\bAIza[0-9A-Za-z\-_]{20,}"#,
        #"\bAKIA[0-9A-Z]{16}\b"#,
        #"\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}"#,
    ].compactMap { try? NSRegularExpression(pattern: $0) }

    static func formatLeaseTTL(_ seconds: Int64) -> String {
        let clamped = max(1, seconds)
        let hours = clamped / 3600
        let minutes = (clamped % 3600) / 60
        let rem = clamped % 60
        if hours > 0 && minutes > 0 { return "\(hours)h \(minutes)m" }
        if hours > 0 { return "\(hours)h" }
        if minutes > 0 && rem > 0 { return "\(minutes)m \(rem)s" }
        if minutes > 0 { return "\(minutes)m" }
        return "\(clamped)s"
    }

    static func extractSafeOrigin(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty,
              let components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              scheme == "http" || scheme == "https",
              let host = components.host, !host.isEmpty else {
            return nil
        }
        let defaultPort = scheme == "https" ? 443 : 80
        if let port = components.port, port > 0, port != defaultPort {
            return "\(scheme)://\(host):\(port)"
        }
        return "\(scheme)://\(host)"
    }

    static func sanitizeDisplayValue(_ raw: String) -> String {
        var cleaned = stripBidiControls(raw.trimmingCharacters(in: .whitespacesAndNewlines))
        cleaned = scrubInlineURLSecrets(cleaned)
        for regex in secretPatterns {
            let range = NSRange(cleaned.startIndex..<cleaned.endIndex, in: cleaned)
            cleaned = regex.stringByReplacingMatches(in: cleaned, range: range, withTemplate: "[redacted]")
        }
        return cleaned
    }

    static func sanitizeUnverifiedReason(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let stripped = stripBidiControls(raw).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !stripped.isEmpty else { return nil }
        let cleaned = sanitizeDisplayValue(stripped).trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? nil : cleaned
    }

    static func sanitizeDisplayFields(_ fields: [SignedDisplayField]) -> [SignedDisplayField] {
        fields.compactMap { field in
            let label = stripBidiControls(field.label.trimmingCharacters(in: .whitespacesAndNewlines))
            guard !label.isEmpty else { return nil }
            let value = isSecretLabel(label) ? "[redacted]" : sanitizeDisplayValue(field.value)
            return SignedDisplayField(label: label, value: value)
        }
    }

    static func projectFallback(_ root: [String: Any]) -> HumanApprovalCardView? {
        guard let cardObj = findHumanApprovalObject(root) else { return nil }
        // Strict trust boundary: read signed fields ONLY from the verified `human_approval/1` object.
        let summary = pickString(cardObj, ["actionSummary", "action_summary", "summary", "action"])
        let actionSummary = summary.map(sanitizeDisplayValue) ?? ""
        let targetHost = pickTargetHost(cardObj).map(sanitizeDisplayValue).flatMap { $0.isEmpty ? nil : $0 }
        let scope = pickString(cardObj, ["scope", "targetScope", "target_scope"]).map(sanitizeDisplayValue).flatMap { $0.isEmpty ? nil : $0 }
        let riskClass = ApprovalRiskClass.parse(pickString(cardObj, ["riskClass", "risk_class", "riskTier", "risk_tier"]))
        let ttlSec = pickLeaseTTLSeconds(cardObj)
        let safeOrigin = pickSafeOrigin(cardObj)
        let rawFields = parseFields(cardObj["signedDisplayFields"] ?? cardObj["signed_display_fields"] ?? cardObj["displayFields"])
        let fields = sanitizeDisplayFields(rawFields)
        let unverified = sanitizeUnverifiedReason(pickString(cardObj, ["unverifiedAgentReason", "unverified_agent_reason", "agentReason"]))
        if actionSummary.isEmpty && targetHost == nil && scope == nil && riskClass == nil &&
            ttlSec == nil && safeOrigin == nil && fields.isEmpty && unverified == nil {
            return nil
        }
        return HumanApprovalCardView(
            actionSummary: actionSummary,
            targetHost: targetHost,
            scope: scope,
            riskClass: riskClass,
            riskTone: riskClass?.tone,
            leaseTtlSeconds: ttlSec,
            leaseTtlLabel: ttlSec.map(formatLeaseTTL),
            safeOrigin: safeOrigin,
            signedDisplayFields: fields,
            unverifiedAgentReason: unverified
        )
    }

    private static func findHumanApprovalObject(_ root: [String: Any]) -> [String: Any]? {
        if isHumanApprovalSchema(root) { return root }
        for key in ["humanApproval", "human_approval", "display"] {
            if let obj = root[key] as? [String: Any], isHumanApprovalSchema(obj) { return obj }
        }
        if let approval = root["approval"] as? [String: Any] {
            if isHumanApprovalSchema(approval) { return approval }
            for key in ["humanApproval", "human_approval", "display"] {
                if let obj = approval[key] as? [String: Any], isHumanApprovalSchema(obj) { return obj }
            }
        }
        return nil
    }

    private static func isHumanApprovalSchema(_ obj: [String: Any]) -> Bool {
        pickString(obj, ["schema", "displaySchema", "display_schema"])?
            .caseInsensitiveCompare(HumanApprovalCardView.schemaVersion) == .orderedSame
    }

    private static func pickTargetHost(_ obj: [String: Any]) -> String? {
        if let single = pickString(obj, ["targetHost", "target_host", "targetNode", "target_node"]) { return single }
        let nodes = (obj["targetNodes"] as? [String] ?? obj["target_nodes"] as? [String] ?? [])
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        return nodes.isEmpty ? nil : nodes.joined(separator: ", ")
    }

    private static func pickLeaseTTLSeconds(_ obj: [String: Any]) -> Int64? {
        for key in ["leaseTtlSeconds", "lease_ttl_seconds"] {
            if let n = (obj[key] as? NSNumber)?.int64Value, n > 0 { return n }
        }
        for key in ["leaseTtlMs", "lease_ttl_ms"] {
            if let ms = (obj[key] as? NSNumber)?.int64Value, ms > 0 { return (ms + 999) / 1000 }
        }
        return nil
    }

    /// Origin strictly accepts `http://` or `https://` `scheme://host[:port]` URLs.
    private static func pickSafeOrigin(_ obj: [String: Any]) -> String? {
        for key in ["originUrl", "origin_url", "origin", "requestOrigin"] {
            guard let raw = obj[key] else { continue }
            if let str = raw as? String, let origin = extractSafeOrigin(str) { return origin }
            if let nested = raw as? [String: Any],
               let urlStr = pickString(nested, ["url", "origin", "originUrl"]),
               let origin = extractSafeOrigin(urlStr) {
                return origin
            }
        }
        return nil
    }

    private static func scrubInlineURLSecrets(_ text: String) -> String {
        guard let regex = try? NSRegularExpression(pattern: #"(?i)https?://(?:(?!https?://)[^\s""'<>])+"#) else { return text }
        let ns = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return text }
        let trailingPunctuation = Set<Character>([")", "]", "}", ",", ";", "."])
        var result = ""
        var cursor = 0
        for match in matches {
            let range = match.range
            if range.location > cursor {
                result += ns.substring(with: NSRange(location: cursor, length: range.location - cursor))
            }
            let rawToken = ns.substring(with: range)
            var candidate = rawToken
            var suffix = ""
            while let last = candidate.last, trailingPunctuation.contains(last), candidate.count > 8 {
                suffix.insert(last, at: suffix.startIndex)
                candidate.removeLast()
            }
            if (candidate.contains("@") || candidate.contains("?")),
               let comps = URLComponents(string: candidate) {
                let hasUserInfo = !(comps.user ?? "").isEmpty || comps.password != nil
                let hasSensitiveQuery = comps.queryItems?.contains { isSecretLabel($0.name) } ?? false
                if (hasUserInfo || hasSensitiveQuery), let origin = extractSafeOrigin(candidate) {
                    result += origin + suffix
                    cursor = range.location + range.length
                    continue
                }
            }
            result += rawToken
            cursor = range.location + range.length
        }
        if cursor < ns.length {
            result += ns.substring(from: cursor)
        }
        return result
    }

    private static func parseFields(_ raw: Any?) -> [SignedDisplayField] {
        guard let list = raw as? [[String: Any]] else { return [] }
        return list.compactMap { item in
            guard let label = pickString(item, ["label", "name"]) else { return nil }
            let value = (item["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return SignedDisplayField(label: label, value: value)
        }
    }

    private static func pickString(_ obj: [String: Any], _ keys: [String]) -> String? {
        for key in keys {
            if let value = (obj[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty {
                return value
            }
        }
        return nil
    }

    private static func isSecretLabel(_ label: String) -> Bool {
        let normalized = label.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            .replacingOccurrences(of: " ", with: "_")
            .replacingOccurrences(of: "-", with: "_")
            .replacingOccurrences(of: ".", with: "_")
        return normalized == "session" || secretLabelParts.contains { normalized.contains($0) }
    }

    private static func stripBidiControls(_ input: String) -> String {
        String(input.unicodeScalars.filter { scalar in
            let v = scalar.value
            return !((0x202A...0x202E).contains(v) || (0x2066...0x2069).contains(v) || v == 0x200E || v == 0x200F || v == 0x061C)
        })
    }
}
