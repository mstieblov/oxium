"""Page Object for the Settings & Device tab."""

from __future__ import annotations

from .base_page import BasePage


class SettingsPage(BasePage):
    def open(self) -> SettingsPage:
        self.go_to_settings()
        return self

    def set_theme(self, mode: str) -> SettingsPage:
        self.app.id(f"theme_radio_{mode.lower()}").tap()
        self.refresh()
        return self

    def toggle_compact_mode(self) -> SettingsPage:
        self.app.id("compact_mode_switch").tap()
        self.refresh()
        return self

    def write_clipboard(self, value: str) -> SettingsPage:
        self.app.id("clipboard_input").type_text(value)
        self.app.id("clipboard_write_btn").tap()
        self.refresh()
        return self

    def read_clipboard(self) -> SettingsPage:
        self.app.id("clipboard_read_btn").tap()
        self.refresh()
        return self

    def reset_app_state(self) -> SettingsPage:
        self.scroll_to("reset_state_btn", max_swipes=4, dy=-600)
        self.app.id("reset_state_btn").tap()
        self.refresh()
        return self

    @property
    def theme_status(self):
        return self.app.id("theme_status_label")

    @property
    def orientation_label(self):
        return self.app.id("orientation_label")

    @property
    def font_scale_label(self):
        return self.app.id("font_scale_label")

    @property
    def locale_label(self):
        return self.app.id("locale_label")

    @property
    def deep_link_label(self):
        return self.app.id("deep_link_label")

    @property
    def clipboard_value(self):
        return self.app.id("clipboard_value_label")

    @property
    def notif_permission_status(self):
        return self.app.id("notif_permission_status_label")
