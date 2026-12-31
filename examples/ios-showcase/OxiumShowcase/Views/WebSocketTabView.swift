import SwiftUI

struct WebSocketTabView: View {
    let client: ShowcaseClient
    let resetToken: Int

    @State private var wsUrl = ShowcaseEndpoints.wsEchoUrl
    @State private var wsStatus = "DISCONNECTED"
    @State private var messageText = "hello oxium"
    @State private var latestMessage = "(none)"
    @State private var orderBanner = "No live order updates"
    @State private var pingSeq = 1
    @State private var nextId = 1
    @State private var logs: [WsLogEntry] = []
    @State private var task: URLSessionWebSocketTask?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("WebSocket")
                .font(.title2.bold())
                .accessibilityIdentifier("ws_header")
            Text("Live wss:// stream for server-push, auto-reply, and ACK verification.")
                .font(.caption)
                .foregroundStyle(.secondary)

            TextField("WebSocket URL", text: $wsUrl)
                .textFieldStyle(.roundedBorder)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .accessibilityIdentifier("ws_url_input")

            HStack(spacing: 8) {
                Button("Connect") { connect() }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("ws_connect_btn")

                Button("Disconnect") { disconnect() }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("ws_disconnect_btn")
            }

            GroupBox {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text(wsStatus)
                            .font(.headline)
                            .foregroundStyle(.orange)
                            .accessibilityIdentifier("ws_status_label")
                        Spacer()
                        Text("Frames: \(logs.count)")
                            .font(.caption)
                            .accessibilityIdentifier("ws_frame_count_label")
                    }
                    Text(orderBanner)
                        .font(.subheadline.weight(.medium))
                        .accessibilityIdentifier("ws_order_banner")
                    Text("Latest: \(latestMessage)")
                        .font(.caption)
                        .accessibilityIdentifier("ws_latest_message")
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }

            TextField("Message Payload", text: $messageText)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("ws_message_input")

            HStack(spacing: 8) {
                Button("Send Text") { sendText(messageText) }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("ws_send_btn")

                Button("Send PING") {
                    let payload = #"{"type":"PING","seq":\#(pingSeq)}"#
                    pingSeq += 1
                    sendText(payload)
                }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("ws_send_ping_json_btn")

                Button("Clear") { logs.removeAll() }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("ws_clear_log_btn")
            }

            ScrollView {
                LazyVStack(spacing: 6) {
                    ForEach(logs) { entry in
                        Text("[\(entry.direction)] \(entry.payload)")
                            .font(.caption.monospaced())
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(8)
                            .background(Color(.secondarySystemBackground))
                            .clipShape(RoundedRectangle(cornerRadius: 6))
                    }
                }
            }
            .accessibilityIdentifier("ws_log_list")
        }
        .padding()
        .onDisappear {
            task?.cancel(with: .normalClosure, reason: nil)
            task = nil
        }
        .onChange(of: resetToken) { _ in
            task?.cancel(with: .normalClosure, reason: nil)
            task = nil
            wsUrl = ShowcaseEndpoints.wsEchoUrl
            wsStatus = "DISCONNECTED"
            messageText = "hello oxium"
            latestMessage = "(none)"
            orderBanner = "No live order updates"
            pingSeq = 1
            logs.removeAll()
        }
    }

    private func connect() {
        task?.cancel(with: .normalClosure, reason: nil)
        let urlSnapshot = wsUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let newTask = client.webSocketTask(url: urlSnapshot) else {
            wsStatus = "ERROR"
            appendLog("SYS", "Invalid URL: \(urlSnapshot)")
            return
        }
        task = newTask
        wsStatus = "CONNECTED"
        newTask.resume()
        appendLog("SYS", "Connected to \(urlSnapshot)")
        receiveLoop(for: newTask)
    }

    private func disconnect() {
        task?.cancel(with: .normalClosure, reason: nil)
        task = nil
        wsStatus = "CLOSED"
        appendLog("SYS", "Disconnected")
    }

    private func sendText(_ text: String) {
        guard let active = task else {
            appendLog("SYS", "Cannot send: not connected")
            return
        }
        active.send(.string(text)) { error in
            DispatchQueue.main.async {
                if let error {
                    appendLog("SYS", "Send error: \(error.localizedDescription)")
                } else {
                    appendLog("OUT", text)
                }
            }
        }
    }

    private func receiveLoop(for active: URLSessionWebSocketTask) {
        active.receive { result in
            DispatchQueue.main.async {
                guard task === active else { return }
                switch result {
                case .success(let message):
                    if case .string(let text) = message {
                        latestMessage = text
                        appendLog("IN", text)
                        if let json = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
                           let orderId = json["order_id"] as? String,
                           let status = json["status"] as? String {
                            orderBanner = "Order \(orderId): \(status)"
                            let ack = #"{"type":"ACK","order_id":"\#(orderId)"}"#
                            active.send(.string(ack)) { _ in }
                            appendLog("OUT", ack)
                        }
                    }
                    receiveLoop(for: active)
                case .failure(let err):
                    wsStatus = "CLOSED"
                    appendLog("SYS", "Closed/Error: \(err.localizedDescription)")
                    task = nil
                }
            }
        }
    }

    private func appendLog(_ direction: String, _ payload: String) {
        logs.insert(WsLogEntry(id: nextId, direction: direction, payload: payload), at: 0)
        nextId += 1
        if logs.count > 50 {
            logs.removeLast(logs.count - 50)
        }
    }
}
