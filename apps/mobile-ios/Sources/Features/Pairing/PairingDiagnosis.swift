import Foundation
import Network

/// A failed address-and-code pairing explained as the first of three checks that failed
/// (packages/goat2-client/runtime/connection/pairingDiagnostics.ts:71-100, pairingDiagnosticsCopy.ts).
public struct PairingDiagnosis: Sendable, Equatable {
    public enum Step: String, Sendable, Equatable, CaseIterable {
        case network
        case hub
        case token
    }

    public enum StepState: String, Sendable, Equatable {
        case passed
        case failed
        case unchecked
    }

    public struct StepResult: Sendable, Equatable, Identifiable {
        public let id: Step
        public let state: StepState
    }

    public let failedStep: Step?
    public let steps: [StepResult]
    public let tailnet: Bool
    public let offline: Bool

    /// Native core errors map onto RN's transient/blocked reasons: unreachable -> network, expired credentials ->
    /// pairing code. Anything else does not say which check failed.
    public static func diagnose(host: String, error: GoatCoreError, isOffline: Bool) -> PairingDiagnosis {
        let failed: Step?
        if isOffline {
            failed = .network
        } else {
            switch error {
            case .environmentOffline, .transportBackpressure: failed = .network
            case .authExpired: failed = .token
            case .invalidPairingInput, .rpcFailure, .coreBindingNotAttached, .mcpAppRefused, .remoteOutdated: failed = nil
            }
        }
        let order = Step.allCases
        let failedIndex = failed.flatMap { order.firstIndex(of: $0) }
        let steps = order.enumerated().map { index, step in
            guard let failedIndex else { return StepResult(id: step, state: .unchecked) }
            return StepResult(id: step, state: index < failedIndex ? .passed : index == failedIndex ? .failed : .unchecked)
        }
        let hostname = Self.hostname(of: host)
        return PairingDiagnosis(
            failedStep: failed,
            steps: steps,
            tailnet: TailnetHost.isTailnet(hostname) || TailnetHost.isSharedAddressSpace(hostname),
            offline: isOffline
        )
    }

    public func title(_ step: Step) -> String {
        switch step {
        case .network: return tailnet ? "Tailscale" : "Network"
        case .hub: return "Hub responds"
        case .token: return "Pairing code"
        }
    }

    public var suggestsLocalNetworkSettings: Bool {
        failedStep == .network && !offline && !tailnet
    }

    public func copy(errorMessage: String) -> String {
        switch failedStep {
        case .network:
            if offline { return "This phone is offline. Connect to Wi\u{2011}Fi or cellular, then try again." }
            if tailnet {
                return "Can't reach the hub over Tailscale. Open Tailscale on this phone, turn it on, and sign in to the same tailnet as the hub. If it is on, check the hub is awake."
            }
            return "Can't reach this address. Check the phone is on the same network as the hub, that Local Network access is enabled for GOAT in iOS Settings, or use the hub's Tailscale QR code."
        case .hub:
            return "The address answered, but not as a GOAT hub this app can use. Check the address and that GOAT on the hub is up to date."
        case .token:
            return "The hub rejected the pairing code. It may be used or expired. Show a new QR code on the hub and scan again."
        case nil:
            return errorMessage
        }
    }

    static func hostname(of host: String) -> String {
        let trimmed = host.trimmingCharacters(in: .whitespacesAndNewlines)
        let withScheme = trimmed.contains("://") ? trimmed : "http://\(trimmed)"
        return URLComponents(string: withScheme)?.host ?? trimmed
    }
}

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

    private enum Cause: String {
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
            suggestsLocalNetworkSettings: failed == .host && !usesRelay && (cause == .timeout || cause == .unknown)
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

    private static func label(_ part: Part, host: String) -> String {
        switch part {
        case .phone: "This phone"
        case .relay: "Relay"
        case .host: "GOAT on \(host)"
        }
    }

    private static func headline(_ cause: Cause, host: String) -> String {
        switch cause {
        case .offline: "This phone is offline"
        case .refused: "GOAT on \(host) did not accept this phone"
        case .relayAuth: "The relay did not accept this connection"
        case .hostOffline: "\(host) is not connected to the relay"
        case .timeout: "\(host) did not answer in time"
        case .busy: "The relay has too many connections"
        case .unknown: "GOAT on \(host) did not answer"
        }
    }

    private static func steps(_ cause: Cause, host: String, hasAddress: Bool, usesRelay: Bool) -> [String] {
        switch cause {
        case .offline:
            return ["Connect this phone to Wi\u{2011}Fi or cellular. GOAT reconnects on its own."]
        case .refused:
            return [
                "On \(host), open Settings > Connections and show a new pairing code.",
                "Remove \(host) from this phone, then pair it again.",
            ]
        case .relayAuth:
            return ["Reconnect. If it keeps failing, pair this phone with \(host) again."]
        case .busy:
            return ["Wait a minute. GOAT retries on its own.", "Close GOAT on devices you are not using."]
        case .hostOffline:
            return ["Make sure \(host) is awake, online and running GOAT.", "Reconnect."]
        case .timeout, .unknown:
            var steps = ["Make sure \(host) is awake and running GOAT."]
            if hasAddress { steps.append("Check that the address is current and that this phone is on the same network or tailnet.") }
            if !usesRelay { steps.append("Allow Local Network access for GOAT in iOS Settings.") }
            steps.append("Reconnect. If it keeps failing, copy the diagnostics.")
            return steps
        }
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
