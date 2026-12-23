import Foundation

/// Which side has to be updated before the phone and a computer understand each other (goat2-client handshake.ts:77-86).
enum HostProtocolMismatch: Equatable, Sendable {
    case updateApp, updateComputer

    /// The phone wire this app speaks (goat2-client wire.ts:57-58).
    static let version = 1, minimumVersion = 1

    /// Nil when the ranges overlap, or when the computer names none.
    init?(phoneHello root: [String: Any]) {
        let hello = root["hello"] as? [String: Any]
        guard let host = (hello?["protocolVersion"] as? NSNumber)?.intValue, let oldest = (hello?["minProtocolVersion"] as? NSNumber)?.intValue else { return nil }
        if host < Self.minimumVersion { self = .updateComputer } else if oldest > Self.version { self = .updateApp } else { return nil }
    }

    func title(computer: String, locale: Locale) -> String {
        switch self {
        case .updateApp: GoatL10n.sourceText("Update GOAT on this phone", ko: "이 휴대폰의 GOAT를 업데이트하세요", locale: locale)
        case .updateComputer: GoatL10n.sourceText("Update GOAT on \(computer)", ko: "\(computer)의 GOAT를 업데이트하세요", locale: locale)
        }
    }

    func detail(computer: String, locale: Locale) -> String {
        switch self {
        case .updateApp:
            GoatL10n.sourceText("\(computer) runs a newer GOAT that this version of the app cannot talk to.",
                                ko: "\(computer)의 GOAT가 더 최신 버전이어서 이 앱 버전과 통신할 수 없습니다.", locale: locale)
        case .updateComputer:
            GoatL10n.sourceText("\(computer) runs an older GOAT that this app cannot talk to.",
                                ko: "\(computer)의 GOAT가 이전 버전이어서 이 앱과 통신할 수 없습니다.", locale: locale)
        }
    }
}

extension WorkspaceViewModel {
    /// The mismatch with the computer the Threads tab shows.
    var protocolMismatch: (computer: String, side: HostProtocolMismatch)? {
        guard let machine = activeMachine,
              let side = (client as? any ThreadListRoutingClient)?.listFacts?.protocolMismatch(environmentID: machine.id) else { return nil }
        return (machine.name, side)
    }
}
