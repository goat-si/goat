import Foundation

enum HostProtocolMismatch: Equatable, Sendable { case updateApp, updateComputer }

extension LiveThreadListFacts {
    func protocolMismatch(environmentID: String) -> HostProtocolMismatch? { nil }
}
