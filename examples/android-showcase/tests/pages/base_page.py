"""Shared navigation and base helpers for Oxium Showcase Page Objects."""

from __future__ import annotations

import time

from oxium import AppDriver, expect


class BasePage:
    """Base Page Object exposing bottom-bar tab navigation."""

    def __init__(self, app: AppDriver) -> None:
        self.app = app

    def refresh(self) -> None:
        """Clears API 33+ UiAutomation node cache so Compose recompositions are immediately visible."""
        self.app.clear_cache()

    def wait_for_visible(
        self,
        test_id: str,
        *,
        timeout_s: float = 8.0,
    ) -> None:
        """Polls `test_id` while refreshing API 33+ UiAutomation cache until visible."""
        deadline = time.monotonic() + timeout_s
        target = self.app.id(test_id)
        while time.monotonic() < deadline:
            self.refresh()
            if target.is_visible():
                return
            time.sleep(0.2)
        self.refresh()
        expect(target).to_be_visible()

    def wait_for_text(
        self,
        test_id: str,
        expected: str,
        *,
        timeout_s: float = 8.0,
    ) -> None:
        """Polls `test_id` while refreshing API 33+ UiAutomation cache until text equals `expected`."""
        deadline = time.monotonic() + timeout_s
        target = self.app.id(test_id)
        while time.monotonic() < deadline:
            self.refresh()
            if target.text() == expected:
                return
            time.sleep(0.2)
        self.refresh()
        expect(target).to_have_text(expected)

    def scroll_to(
        self,
        test_id: str,
        *,
        max_swipes: int = 8,
        dy: int = -700,
    ) -> None:
        """Scrolls down until `test_id` is visible, refreshing API 33+ UiAutomation cache."""
        target = self.app.id(test_id)
        for _ in range(max_swipes):
            self.refresh()
            if target.is_visible():
                return
            try:
                target.scroll_until_visible(
                    max_swipes=1,
                    dy=dy,
                    timeout_ms=1000,
                )
                return
            except AssertionError:
                pass
        self.refresh()
        expect(target).to_be_visible()

    def go_to_controls(self) -> None:
        self.app.id("nav_tab_controls").tap()
        self.refresh()
        expect(self.app.id("controls_header")).to_be_visible()

    def go_to_netmock(self) -> None:
        self.app.id("nav_tab_netmock").tap()
        self.refresh()
        expect(self.app.id("netmock_header")).to_be_visible()

    def go_to_graphql(self) -> None:
        self.app.id("nav_tab_graphql").tap()
        self.refresh()
        expect(self.app.id("gql_header")).to_be_visible()

    def go_to_websocket(self) -> None:
        self.app.id("nav_tab_websocket").tap()
        self.refresh()
        expect(self.app.id("ws_header")).to_be_visible()

    def go_to_settings(self) -> None:
        self.app.id("nav_tab_settings").tap()
        self.refresh()
        expect(self.app.id("theme_status_label")).to_be_visible()
