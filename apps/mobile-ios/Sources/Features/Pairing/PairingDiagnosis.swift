import Foundation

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
