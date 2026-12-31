"""Page Object for the WebSocket tab."""

from __future__ import annotations

from .base_page import BasePage


class WebSocketPage(BasePage):
    def open(self) -> WebSocketPage:
        self.go_to_websocket()
        return self

    def connect(self) -> WebSocketPage:
        self.app.id("ws_connect_btn").tap()
        self.refresh()
        return self

    def disconnect(self) -> WebSocketPage:
        self.app.id("ws_disconnect_btn").tap()
        self.refresh()
        return self

    def send_text(self, message: str) -> WebSocketPage:
        self.app.id("ws_message_input").type_text(message)
        self.app.id("ws_send_btn").tap()
        self.refresh()
        return self

    def send_ping_json(self) -> WebSocketPage:
        self.app.id("ws_send_ping_json_btn").tap()
        self.refresh()
        return self

    def clear_log(self) -> WebSocketPage:
        self.app.id("ws_clear_log_btn").tap()
        self.refresh()
        return self

    @property
    def status_label(self):
        return self.app.id("ws_status_label")

    @property
    def order_banner(self):
        return self.app.id("ws_order_banner")

    @property
    def latest_message(self):
        return self.app.id("ws_latest_message")

    @property
    def frame_count(self):
        return self.app.id("ws_frame_count_label")
