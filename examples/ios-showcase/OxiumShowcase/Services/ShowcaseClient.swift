import Foundation

enum ShowcaseEndpoints {
    static let restBase = "https://jsonplaceholder.typicode.com"
    static let httpbinGet = "https://httpbin.org/get?source=oxium_showcase"
    static let graphqlUrl = "https://countries.trevorblades.com/graphql"
    static let wsEchoUrl = "wss://echo.websocket.org"
}

final class ShowcaseClient {
    private let session: URLSession

    init() {
        let config = URLSessionConfiguration.default
        config.timeoutIntervalForRequest = 8
        config.timeoutIntervalForResource = 12
        self.session = URLSession(configuration: config)
    }

    func get(url: String, headers: [String: String] = [:]) async -> HttpCallResult {
        guard let parsed = URL(string: url) else {
            return HttpCallResult(statusCode: 0, body: "", latencyMs: 0, error: "Invalid URL")
        }
        var request = URLRequest(url: parsed)
        request.httpMethod = "GET"
        headers.forEach { request.setValue($0.value, forHTTPHeaderField: $0.key) }
        return await execute(request)
    }

    func getWithRetry(
        url: String,
        maxAttempts: Int = 3,
        retryDelayMs: UInt64 = 150
    ) async -> HttpCallResult {
        let start = Date()
        var lastResult: HttpCallResult?
        for attempt in 1...maxAttempts {
            let result = await get(url: url)
            let elapsed = Int(Date().timeIntervalSince(start) * 1000)
            lastResult = HttpCallResult(
                statusCode: result.statusCode,
                body: result.body,
                latencyMs: elapsed,
                attempts: attempt,
                error: result.error
            )
            if (200...299).contains(result.statusCode) || result.statusCode == 599 {
                return lastResult!
            }
            if [0, 500, 502, 503, 504].contains(result.statusCode) && attempt < maxAttempts {
                try? await Task.sleep(nanoseconds: retryDelayMs * 1_000_000)
                continue
            }
            return lastResult!
        }
        return lastResult ?? HttpCallResult(
            statusCode: 0,
            body: "",
            latencyMs: Int(Date().timeIntervalSince(start) * 1000),
            attempts: maxAttempts,
            error: "No response"
        )
    }

    func postJson(
        url: String,
        payload: [String: Any],
        headers: [String: String] = [:]
    ) async -> HttpCallResult {
        guard let parsed = URL(string: url) else {
            return HttpCallResult(statusCode: 0, body: "", latencyMs: 0, error: "Invalid URL")
        }
        var request = URLRequest(url: parsed)
        request.httpMethod = "POST"
        request.setValue("application/json; charset=utf-8", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        headers.forEach { request.setValue($0.value, forHTTPHeaderField: $0.key) }
        request.httpBody = try? JSONSerialization.data(withJSONObject: payload)
        return await execute(request)
    }

    func webSocketTask(url: String) -> URLSessionWebSocketTask? {
        guard let parsed = URL(string: url) else { return nil }
        return session.webSocketTask(with: parsed)
    }

    private func execute(_ request: URLRequest) async -> HttpCallResult {
        let start = Date()
        do {
            let (data, response) = try await session.data(for: request)
            let code = (response as? HTTPURLResponse)?.statusCode ?? 0
            let body = String(data: data, encoding: .utf8) ?? ""
            return HttpCallResult(
                statusCode: code,
                body: body,
                latencyMs: Int(Date().timeIntervalSince(start) * 1000)
            )
        } catch {
            return HttpCallResult(
                statusCode: 0,
                body: "",
                latencyMs: Int(Date().timeIntervalSince(start) * 1000),
                error: error.localizedDescription
            )
        }
    }
}
