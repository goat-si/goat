import Foundation
import Network

/// Shared Tailscale and RFC 1918 LAN address classification (packages/goat2-client host-classification).
enum TailnetHost {
    /// The addresses the phone transport dials directly: private IPv4, Tailscale and unique local IPv6
    /// (crates/goat2-pen-proto is_allowed_qr_direct_ip).
    static func isDialable(_ host: String) -> Bool {
        if let octets = parseIPv4Octets(host) {
            return isSharedAddressSpace(host) || (octets[0] != 127 && isPrivateLANIPv4(host))
        }
        guard let address = IPv6Address(host), let first = address.rawValue.first else { return false }
        return first & 0xFE == 0xFC
    }

    /// A full <name>.<tailnet>.ts.net name, the only host names the phone transport resolves
    /// (crates/goat2-mobile-transport client.rs parse_magicdns_hint). Nil for any other name.
    static func magicDNSName(_ host: String) -> String? {
        var name = host.lowercased()
        if name.hasSuffix(".") { name.removeLast() }
        let labels = name.split(separator: ".", omittingEmptySubsequences: false)
        guard name.hasSuffix(".ts.net"), name.utf8.count <= 253, labels.count >= 4, labels.allSatisfy({ label in
            (1...63).contains(label.utf8.count) && !label.hasPrefix("-") && !label.hasSuffix("-")
                && label.utf8.allSatisfy { (48...57).contains($0) || (97...122).contains($0) || $0 == 45 }
        }) else { return nil }
        return name
    }

    static func isTailnet(_ hostname: String) -> Bool {
        let lower = hostname.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        return lower.hasSuffix(".ts.net") || lower.hasPrefix("fd7a:115c:a1e0:")
    }

    static func parseIPv4Octets(_ host: String) -> [Int]? {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var octets: [Int] = []
        octets.reserveCapacity(4)
        for part in parts {
            guard (1...3).contains(part.count),
                  part.allSatisfy({ $0.isASCII && $0.isNumber }),
                  let value = Int(part),
                  (0...255).contains(value) else {
                return nil
            }
            octets.append(value)
        }
        return octets
    }

    static func isSharedAddressSpace(_ hostname: String) -> Bool {
        guard let octets = parseIPv4Octets(hostname) else { return false }
        return octets[0] == 100 && (64...127).contains(octets[1])
    }

    static func isPrivateLANIPv4(_ host: String) -> Bool {
        guard let octets = parseIPv4Octets(host) else { return false }
        return octets[0] == 10
            || (octets[0] == 192 && octets[1] == 168)
            || (octets[0] == 172 && (16...31).contains(octets[1]))
            || octets[0] == 127
    }
}

// MARK: - Saved environments

/// What the transport reported about the last connection attempt that closed.
public struct ConnectionFailureReport: Equatable, Sendable {
    public var closeCode: UInt16?
    public var refusalReason: String?
    public var error: String?
    public var attempts: Int

    public init(closeCode: UInt16?, refusalReason: String?, error: String?, attempts: Int) {
        self.closeCode = closeCode
        self.refusalReason = refusalReason
        self.error = error
        self.attempts = attempts
    }

    /// The trace id a relay or host put in its error text.
    public var traceID: String? {
        guard let error, let match = error.firstMatch(of: /(?i)trace[ _-]?id["']?\s*[:=]\s*["']?([A-Za-z0-9-]{8,64})/) else { return nil }
        return String(match.1)
    }
}

/// Why a saved environment is not connected, in the order the connection is made, and what to try
/// (packages/goat2-client/runtime/connection/diagnosis.ts presentConnectionDiagnosis). A Pen route is
/// phone, relay, host. A machine without relays is phone, host.
public struct ConnectionDiagnosis: Equatable, Sendable {
    public enum Part: String, Sendable { case phone, relay, host }
    public enum Outcome: Sendable { case ok, failed, unchecked }

    public struct Hop: Equatable, Sendable, Identifiable {
        public let id: Part
        public let label: String
        public let result: Outcome
    }

    public struct Fact: Equatable, Sendable, Identifiable {
        public let label: String
        public let value: String
        public var id: String { label }
    }

    public let headline: String
    public let hops: [Hop]
    public let steps: [String]
    public let facts: [Fact]
    /// A LAN address that does not answer can be iOS refusing Local Network access.
    public let suggestsLocalNetworkSettings: Bool

    private let cause: Cause
    private let host: String
    private let hasAddress: Bool
    private let usesRelay: Bool

    private enum Cause: String, Sendable {
        case offline = "phone_offline", refused = "not_accepted", relayAuth = "relay_auth", hostOffline = "host_offline"
        case timeout, busy, unknown
    }

    /// Nil while the machine is connected, or while its first attempt is still running.
    public static func diagnose(
        host: String, status: MachineConnectionStatus, failure: ConnectionFailureReport?, usesRelay: Bool,
        address: String?, isPhoneOffline: Bool, appVersion: String?
    ) -> ConnectionDiagnosis? {
        switch status {
        case .online, .degraded: return nil
        case .connecting where failure?.closeCode == nil && failure?.error == nil && !isPhoneOffline: return nil
        case .connecting, .offline, .authExpired: break
        }
        let cause = cause(status: status, failure: failure, isPhoneOffline: isPhoneOffline)
        let failed: Part = switch cause {
        case .offline: .phone
        case .relayAuth, .busy: usesRelay ? .relay : .host
        case .refused, .hostOffline, .timeout, .unknown: .host
        }
        let order: [Part] = usesRelay ? [.phone, .relay, .host] : [.phone, .host]
        let failedIndex = order.firstIndex(of: failed) ?? 0
        // Only these answers prove that the parts before the failed one worked.
        let provesEarlierParts = cause == .refused || cause == .relayAuth || cause == .busy || cause == .hostOffline
        let hops = order.enumerated().map { index, part in
            Hop(id: part, label: label(part, host: host),
                result: index == failedIndex ? .failed : index < failedIndex && provesEarlierParts ? .ok : .unchecked)
        }
        var facts: [Fact] = [Fact(label: "Cause", value: cause.rawValue)]
        func add(_ label: String, _ value: String?) {
            guard let value = value?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return }
            facts.append(Fact(label: label, value: value))
        }
        add("Close code", failure?.closeCode.map(String.init))
        add("Refusal", failure?.refusalReason)
        add("Attempts", failure.flatMap { $0.attempts > 0 ? String($0.attempts) : nil })
        add("Route", usesRelay ? (address == nil ? "Relay" : "Direct, then relay") : "Direct")
        add("Address", address)
        add("App version", appVersion)
        add("Error", failure?.error.map(DiagnosticsRedactor.redact))
        add("Trace ID", failure?.traceID)
        return ConnectionDiagnosis(
            headline: headline(cause, host: host), hops: hops,
            steps: steps(cause, host: host, hasAddress: address != nil, usesRelay: usesRelay), facts: facts,
            suggestsLocalNetworkSettings: failed == .host && !usesRelay && (cause == .timeout || cause == .unknown),
            cause: cause, host: host, hasAddress: address != nil, usesRelay: usesRelay
        )
    }

    /// Pen close codes (crates/goat2-pen-proto/src/pen/wire.rs:14-27).
    private static func cause(status: MachineConnectionStatus, failure: ConnectionFailureReport?, isPhoneOffline: Bool) -> Cause {
        if isPhoneOffline { return .offline }
        if status == .authExpired || failure?.closeCode == 4401 || failure?.refusalReason != nil { return .refused }
        return switch failure?.closeCode {
        case 4403: .relayAuth
        case 4404: .hostOffline
        case 4408: .timeout
        case 4429, 4430: .busy
        default: .unknown
        }
    }

    private static func text(_ value: GoatL10nSourceText, locale: Locale?) -> String {
        locale.map { GoatL10n.sourceText(value, locale: $0) } ?? value.text
    }

    private static func label(_ part: Part, host: String, locale: Locale? = nil) -> String {
        switch part {
        case .phone: text("This phone", locale: locale)
        case .relay: text("Relay", locale: locale)
        case .host: text("GOAT on \(host)", locale: locale)
        }
    }

    private static func headline(_ cause: Cause, host: String, locale: Locale? = nil) -> String {
        switch cause {
        case .offline: text("This phone is offline", locale: locale)
        case .refused: text("GOAT on \(host) did not accept this phone", locale: locale)
        case .relayAuth: text("The relay did not accept this connection", locale: locale)
        case .hostOffline: text("\(host) is not connected to the relay", locale: locale)
        case .timeout: text("\(host) did not answer in time", locale: locale)
        case .busy: text("The relay has too many connections", locale: locale)
        case .unknown: text("GOAT on \(host) did not answer", locale: locale)
        }
    }

    private static func steps(_ cause: Cause, host: String, hasAddress: Bool, usesRelay: Bool, locale: Locale? = nil) -> [String] {
        switch cause {
        case .offline:
            return [text("Connect this phone to Wi\u{2011}Fi or cellular. GOAT reconnects on its own.", locale: locale)]
        case .refused:
            return [
                text("On \(host), open Settings > Connections and show a new pairing code.", locale: locale),
                text("Remove \(host) from this phone, then pair it again.", locale: locale),
            ]
        case .relayAuth:
            return [text("Reconnect. If it keeps failing, pair this phone with \(host) again.", locale: locale)]
        case .busy:
            return [text("Wait a minute. GOAT retries on its own.", locale: locale), text("Close GOAT on devices you are not using.", locale: locale)]
        case .hostOffline:
            return [text("Make sure \(host) is awake, online and running GOAT.", locale: locale), text("Reconnect.", locale: locale)]
        case .timeout, .unknown:
            var steps = [text("Make sure \(host) is awake and running GOAT.", locale: locale)]
            if hasAddress { steps.append(text("Check that the address is current and that this phone is on the same network or tailnet.", locale: locale)) }
            if !usesRelay { steps.append(text("Allow Local Network access for GOAT in iOS Settings.", locale: locale)) }
            steps.append(text("Reconnect. If it keeps failing, copy the diagnostics.", locale: locale))
            return steps
        }
    }

    struct Display {
        let headline: String
        let hops: [Hop]
        let steps: [String]
        let facts: [Fact]
    }

    func localized(locale: Locale) -> Display {
        let translatedHops = hops.map { Hop(id: $0.id, label: Self.label($0.id, host: host, locale: locale), result: $0.result) }
        let translatedFacts = facts.map { fact in
            let label: String = switch fact.label {
            case "Cause": Self.text("Cause", locale: locale)
            case "Close code": Self.text("Close code", locale: locale)
            case "Refusal": Self.text("Refusal", locale: locale)
            case "Attempts": Self.text("Attempts", locale: locale)
            case "Route": Self.text("Route", locale: locale)
            case "Address": Self.text("Address", locale: locale)
            case "App version": Self.text("App version", locale: locale)
            case "Error": Self.text("Error", locale: locale)
            case "Trace ID": Self.text("Trace ID", locale: locale)
            default: fact.label
            }
            let value: String
            if fact.label == "Route" {
                switch fact.value {
                case "Relay": value = Self.text("Relay", locale: locale)
                case "Direct, then relay": value = Self.text("Direct, then relay", locale: locale)
                case "Direct": value = Self.text("Direct", locale: locale)
                default: value = fact.value
                }
            } else {
                value = fact.value
            }
            return Fact(label: label, value: value)
        }
        return Display(
            headline: Self.headline(cause, host: host, locale: locale), hops: translatedHops,
            steps: Self.steps(cause, host: host, hasAddress: hasAddress, usesRelay: usesRelay, locale: locale),
            facts: translatedFacts
        )
    }

    /// One plain-text block for a bug report (connectionDiagnosisText).
    public func reportText(host: String) -> String {
        let marks = hops.map { hop in
            "\(hop.label): \(hop.result == .ok ? "ok" : hop.result == .failed ? "FAILED" : "not checked")"
        }
        return (["GOAT connection to \(host): \(headline)", ""] + marks + [""] + facts.map { "\($0.label): \($0.value)" })
            .joined(separator: "\n")
    }
}
