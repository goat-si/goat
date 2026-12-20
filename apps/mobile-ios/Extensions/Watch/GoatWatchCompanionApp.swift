// GOAT 2 Native Apple Watch Companion app.
// Target: `GOAT2NativeWatchCompanion` (`si.goat.goat2.native.watchkitapp`, App Group `group.si.goat.goat2.native`).
// Wire-compatible with `WatchConnectivitySessionDriver` (`payload` context + `approvalReply` interactive reply).

#if os(watchOS)
import Foundation
import SwiftUI
import WatchConnectivity

private struct WatchContextEnvelope: Codable, Sendable {
    var v: Int
    var updatedAtMs: Int64
    var activeCount: Int
    var pendingApprovalCount: Int
    var truncated: Bool
    var items: [WatchCompanionItem]
}

private struct WatchCompanionItem: Codable, Identifiable, Sendable {
    var environmentId: String
    var threadId: String
    var title: String
    var project: String
    var phase: String
    var status: String
    var approvalId: String?
    var actionToken: String?

    var id: String { "\(environmentId)::\(threadId)" }
}

private final class WatchOutboundPayloadBox: @unchecked Sendable {
    let payload: [String: Any]
    init(_ payload: [String: Any]) {
        self.payload = payload
    }
}

private enum WatchSessionDispatcher {
    private static let queue = DispatchQueue(label: "si.goat.watch-companion")

    static func sendApproval(
        _ box: WatchOutboundPayloadBox,
        onStatus: @escaping @Sendable (String) -> Void
    ) {
        queue.async {
            guard WCSession.isSupported() else { return }
            let session = WCSession.default
            if session.isReachable {
                session.sendMessage(
                    box.payload,
                    replyHandler: { response in
                        let status = response["status"] as? String ?? "sent"
                        onStatus(status)
                    },
                    errorHandler: { _ in
                        queue.async {
                            WCSession.default.transferUserInfo(box.payload)
                            onStatus("queued")
                        }
                    }
                )
            } else {
                session.transferUserInfo(box.payload)
                onStatus("queued")
            }
        }
    }
}

@MainActor
private final class WatchCompanionSessionStore: NSObject, ObservableObject {
    @Published var snapshot: WatchContextEnvelope?
    @Published var statusNote: String?

    override init() {
        super.init()
        if WCSession.isSupported() {
            let session = WCSession.default
            session.delegate = self
            session.activate()
            if let json = session.receivedApplicationContext["payload"] as? String {
                applyContextJSON(json)
            }
        }
    }

    func sendApproval(item: WatchCompanionItem, decision: String) {
        guard let approvalId = item.approvalId,
              let actionToken = item.actionToken,
              WCSession.isSupported()
        else {
            return
        }
        let reply: [String: Any] = [
            "v": 1,
            "approvalId": approvalId,
            "actionToken": actionToken,
            "decision": decision,
            "environmentId": item.environmentId,
            "threadId": item.threadId,
            "nonce": UUID().uuidString.lowercased(),
            "issuedAtMs": Int64(Date().timeIntervalSince1970 * 1000),
        ]
        let box = WatchOutboundPayloadBox(["approvalReply": reply])
        WatchSessionDispatcher.sendApproval(box) { [weak self] status in
            Task { @MainActor in
                self?.statusNote = status
            }
        }
    }

    fileprivate func applyContextJSON(_ json: String) {
        guard let data = json.data(using: .utf8),
              let decoded = try? JSONDecoder().decode(WatchContextEnvelope.self, from: data)
        else {
            return
        }
        snapshot = decoded
    }
}

extension WatchCompanionSessionStore: WCSessionDelegate {
    nonisolated func session(
        _ session: WCSession,
        activationDidCompleteWith activationState: WCSessionActivationState,
        error: (any Error)?
    ) {
        guard activationState == .activated,
              let json = session.receivedApplicationContext["payload"] as? String
        else {
            return
        }
        Task { @MainActor in
            self.applyContextJSON(json)
        }
    }

    nonisolated func session(_ session: WCSession, didReceiveApplicationContext applicationContext: [String: Any]) {
        guard let json = applicationContext["payload"] as? String else { return }
        Task { @MainActor in
            self.applyContextJSON(json)
        }
    }
}

@main
struct GoatWatchCompanionApp: App {
    @StateObject private var store = WatchCompanionSessionStore()

    var body: some Scene {
        WindowGroup {
            NavigationStack {
                List {
                    if let statusNote = store.statusNote, !statusNote.isEmpty {
                        Text("Last reply: \(statusNote)")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    if let items = store.snapshot?.items, !items.isEmpty {
                        ForEach(items) { item in
                            VStack(alignment: .leading, spacing: 4) {
                                Text(item.title)
                                    .font(.headline)
                                    .lineLimit(2)
                                Text("\(item.project) · \(item.status)")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                if item.phase == "waiting_for_approval", item.approvalId != nil, item.actionToken != nil {
                                    HStack(spacing: 8) {
                                        Button("Approve") {
                                            store.sendApproval(item: item, decision: "approve")
                                        }
                                        .buttonStyle(.borderedProminent)
                                        Button("Deny") {
                                            store.sendApproval(item: item, decision: "deny")
                                        }
                                        .buttonStyle(.bordered)
                                    }
                                }
                            }
                        }
                    } else {
                        Text("No active GOAT runs")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }
                .navigationTitle("GOAT 2")
            }
        }
    }
}
#endif
