"""WebSocket POM tests verifying live push frames, auto-reply, ACK assertions, and disconnect."""

from __future__ import annotations

from oxium import NetworkController, expect

from pages import WebSocketPage


def test_websocket_server_push_triggers_client_ack(
    websocket_page: WebSocketPage,
    net: NetworkController,
) -> None:
    ws = net.ws("/", host="echo.websocket.org")
    ws.auto_reply('"PING"', {"type": "PONG", "ok": True})

    websocket_page.open().connect()
    expect(ws).to_be_connected()
    websocket_page.wait_for_text("ws_status_label", "CONNECTED")

    # Push a simulated server order update -> app updates banner & replies with ACK JSON
    ws.push_json({"type": "ORDER_UPDATE", "order_id": "ORD-42", "status": "SHIPPED"})
    websocket_page.wait_for_text("ws_order_banner", "Order ORD-42: SHIPPED")
    expect(ws).to_have_received_json({"type": "ACK", "order_id": "ORD-42"})

    # Send PING -> verify server auto-reply PONG arrives in the UI
    websocket_page.send_ping_json()
    websocket_page.refresh()
    expect(websocket_page.latest_message).to_contain_text("PONG")

    websocket_page.disconnect()
    websocket_page.wait_for_text("ws_status_label", "CLOSED")
    assert len(net.ws_frames()) >= 3
