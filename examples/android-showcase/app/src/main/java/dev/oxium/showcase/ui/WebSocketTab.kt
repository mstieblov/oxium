package dev.oxium.showcase.ui

import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.oxium.showcase.model.WsLogEntry
import dev.oxium.showcase.net.ShowcaseClient
import dev.oxium.showcase.net.ShowcaseEndpoints
import okhttp3.WebSocket
import org.json.JSONObject

@Composable
fun WebSocketTab(
    client: ShowcaseClient,
    resetToken: Int,
) {
    val mainHandler = remember { Handler(Looper.getMainLooper()) }
    var wsUrl by remember(resetToken) { mutableStateOf(ShowcaseEndpoints.WS_ECHO_URL) }
    var wsStatus by remember(resetToken) { mutableStateOf("DISCONNECTED") }
    var messageText by remember(resetToken) { mutableStateOf("hello oxium") }
    var latestMessage by remember(resetToken) { mutableStateOf("(none)") }
    var orderBanner by remember(resetToken) { mutableStateOf("No live order updates") }
    var pingSeq by remember(resetToken) { mutableIntStateOf(1) }
    var nextId by remember(resetToken) { mutableLongStateOf(1L) }
    val logs = remember(resetToken) { mutableStateListOf<WsLogEntry>() }
    var socket by remember(resetToken) { mutableStateOf<WebSocket?>(null) }

    fun appendLog(direction: String, payload: String) {
        logs.add(0, WsLogEntry(id = nextId++, direction = direction, payload = payload))
        if (logs.size > 50) {
            logs.removeRange(50, logs.size)
        }
    }

    DisposableEffect(resetToken) {
        onDispose {
            mainHandler.removeCallbacksAndMessages(null)
            socket?.close(1000, "tab_disposed")
            socket = null
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Spacer(modifier = Modifier.height(4.dp))
        Text(
            text = "WebSocket",
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("ws_header"),
        )
        Text(
            text = "Live wss:// stream for server-push, auto-reply, and ACK verification.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        OutlinedTextField(
            value = wsUrl,
            onValueChange = { wsUrl = it },
            label = { Text("WebSocket URL") },
            singleLine = true,
            modifier = Modifier
                .fillMaxWidth()
                .testTag("ws_url_input"),
        )

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Button(
                onClick = {
                    val urlSnapshot = wsUrl.trim()
                    socket?.close(1000, "reconnecting")
                    wsStatus = "CONNECTING"
                    var created: WebSocket? = null
                    val newSocket = client.openWebSocket(
                        url = urlSnapshot,
                        onOpen = {
                            mainHandler.post {
                                if (socket === created) {
                                    wsStatus = "CONNECTED"
                                    appendLog("SYS", "Connected to $urlSnapshot")
                                }
                            }
                        },
                        onMessage = { text ->
                            mainHandler.post {
                                if (socket !== created) return@post
                                latestMessage = text
                                appendLog("IN", text)
                                runCatching {
                                    val json = JSONObject(text)
                                    val orderId = json.optString("order_id", "")
                                    val status = json.optString("status", "")
                                    if (orderId.isNotBlank() && status.isNotBlank()) {
                                        orderBanner = "Order $orderId: $status"
                                        val ack = JSONObject()
                                            .put("type", "ACK")
                                            .put("order_id", orderId)
                                            .toString()
                                        created?.send(ack)
                                        appendLog("OUT", ack)
                                    }
                                }
                            }
                        },
                        onClosing = { code, reason ->
                            mainHandler.post {
                                if (socket === created) {
                                    wsStatus = "CLOSING"
                                    appendLog("SYS", "Closing ($code): $reason")
                                }
                            }
                        },
                        onClosed = { code, reason ->
                            mainHandler.post {
                                if (socket === created) {
                                    wsStatus = "CLOSED"
                                    appendLog("SYS", "Closed ($code): $reason")
                                    socket = null
                                }
                            }
                        },
                        onFailure = { err, resp ->
                            mainHandler.post {
                                if (socket === created) {
                                    wsStatus = "ERROR"
                                    appendLog("SYS", "Error: ${err.message ?: resp?.code ?: "unknown"}")
                                    socket = null
                                }
                            }
                        },
                    )
                    created = newSocket
                    socket = newSocket
                },
                modifier = Modifier
                    .weight(1f)
                    .testTag("ws_connect_btn"),
            ) {
                Text("Connect")
            }

            OutlinedButton(
                onClick = {
                    socket?.close(1000, "user_disconnect")
                    socket = null
                    wsStatus = "CLOSED"
                },
                modifier = Modifier
                    .weight(1f)
                    .testTag("ws_disconnect_btn"),
            ) {
                Text("Disconnect")
            }
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        ) {
            Column(
                modifier = Modifier.padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(
                        text = wsStatus,
                        fontWeight = FontWeight.Bold,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.testTag("ws_status_label"),
                    )
                    Text(
                        text = "Frames: ${logs.size}",
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.testTag("ws_frame_count_label"),
                    )
                }
                Text(
                    text = orderBanner,
                    fontWeight = FontWeight.Medium,
                    modifier = Modifier.testTag("ws_order_banner"),
                )
                Text(
                    text = "Latest: $latestMessage",
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.testTag("ws_latest_message"),
                )
            }
        }

        OutlinedTextField(
            value = messageText,
            onValueChange = { messageText = it },
            label = { Text("Message Payload") },
            singleLine = true,
            modifier = Modifier
                .fillMaxWidth()
                .testTag("ws_message_input"),
        )

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Button(
                onClick = {
                    val sent = socket?.send(messageText) ?: false
                    if (sent) {
                        appendLog("OUT", messageText)
                    } else {
                        appendLog("SYS", "Cannot send: not connected")
                    }
                },
                modifier = Modifier
                    .weight(1f)
                    .testTag("ws_send_btn"),
            ) {
                Text("Send Text")
            }

            OutlinedButton(
                onClick = {
                    val payload = JSONObject()
                        .put("type", "PING")
                        .put("seq", pingSeq++)
                        .toString()
                    val sent = socket?.send(payload) ?: false
                    if (sent) {
                        appendLog("OUT", payload)
                    } else {
                        appendLog("SYS", "Cannot send PING: not connected")
                    }
                },
                modifier = Modifier
                    .weight(1f)
                    .testTag("ws_send_ping_json_btn"),
            ) {
                Text("Send PING")
            }

            OutlinedButton(
                onClick = { logs.clear() },
                modifier = Modifier.testTag("ws_clear_log_btn"),
            ) {
                Text("Clear")
            }
        }

        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .weight(1f)
                .testTag("ws_log_list"),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            items(logs, key = { it.id }) { entry ->
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
                ) {
                    Text(
                        text = "[${entry.direction}] ${entry.payload}",
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(8.dp),
                    )
                }
            }
        }
    }
}
