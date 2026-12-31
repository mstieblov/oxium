import Foundation

enum ShowcaseTab: String, CaseIterable, Identifiable {
    case controls
    case netmock
    case graphql
    case websocket
    case settings

    var id: String { rawValue }

    var label: String {
        switch self {
        case .controls: return "Controls"
        case .netmock: return "NetMock"
        case .graphql: return "GraphQL"
        case .websocket: return "WS"
        case .settings: return "Settings"
        }
    }

    var systemImage: String {
        switch self {
        case .controls: return "slider.horizontal.3"
        case .netmock: return "cloud"
        case .graphql: return "chevron.left.forwardslash.chevron.right"
        case .websocket: return "arrow.left.arrow.right"
        case .settings: return "gearshape"
        }
    }
}

enum ThemeMode: String, CaseIterable, Identifiable {
    case system
    case light
    case dark

    var id: String { rawValue }

    var label: String {
        rawValue.capitalized
    }
}

struct PostItem: Identifiable, Equatable {
    let id: Int
    let title: String
    let body: String
    var userId: Int = 1
}

struct CountryResult: Equatable {
    let code: String
    let name: String
    let capital: String
    let currency: String
    let emoji: String
}

struct WsLogEntry: Identifiable, Equatable {
    let id: Int
    let direction: String // "IN" | "OUT" | "SYS"
    let payload: String
}

struct HttpCallResult {
    let statusCode: Int
    let body: String
    let latencyMs: Int
    var attempts: Int = 1
    var error: String? = nil
}
