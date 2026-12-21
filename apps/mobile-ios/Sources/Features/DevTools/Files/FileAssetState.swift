import Foundation

enum FileAssetState {
    enum Failure: Equatable { case disconnected, unavailable }

    static func failure(_ error: any Error) -> Failure {
        if case GoatCoreError.environmentOffline = error { return .disconnected }
        return .unavailable
    }

    static func revised(_ url: URL, revision: Int) -> URL {
        guard revision > 0, !url.isFileURL, var components = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return url }
        components.queryItems = (components.queryItems ?? []) + [URLQueryItem(name: "revision", value: String(revision))]
        return components.url ?? url
    }
}
