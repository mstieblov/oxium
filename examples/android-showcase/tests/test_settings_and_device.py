"""Settings & Device POM tests verifying orientation, font scale, clipboard, theme, and deep links."""

from __future__ import annotations

import time

from oxium import AppDriver, expect

from pages import NetMockPage, SettingsPage


def test_theme_and_compact_mode_switches(settings_page: SettingsPage) -> None:
    settings_page.open()

    settings_page.set_theme("dark")
    expect(settings_page.theme_status).to_have_text("Theme: Dark")

    settings_page.set_theme("light")
    expect(settings_page.theme_status).to_have_text("Theme: Light")

    compact_switch = settings_page.app.id("compact_mode_switch")
    expect(compact_switch).not_to_be_checked()
    settings_page.toggle_compact_mode()
    expect(compact_switch).to_be_checked()


def test_clipboard_roundtrip_via_device_api(
    settings_page: SettingsPage,
    app: AppDriver,
) -> None:
    settings_page.open()
    app.set_clipboard("oxium-secret-token-42")
    settings_page.read_clipboard()
    expect(settings_page.clipboard_value).to_have_text("oxium-secret-token-42")


def test_orientation_and_font_scale_controls(
    settings_page: SettingsPage,
    app: AppDriver,
) -> None:
    settings_page.open()

    try:
        app.set_orientation("landscape")
        time.sleep(0.8)
        settings_page.scroll_to("orientation_label", max_swipes=4, dy=-400)
        expect(settings_page.orientation_label).to_contain_text("LANDSCAPE")
    finally:
        app.set_orientation("portrait")
        time.sleep(0.5)
        settings_page.refresh()

    expect(settings_page.orientation_label).to_contain_text("PORTRAIT")

    try:
        app.set_font_scale(1.3)
        settings_page.refresh()
        expect(settings_page.font_scale_label).to_contain_text("1.30")
    finally:
        app.set_font_scale(1.0)
        settings_page.refresh()


def test_deep_link_opens_netmock_detail_directly(
    netmock_page: NetMockPage,
    app: AppDriver,
) -> None:
    app.open_deep_link("oxium://showcase/netmock/42")
    netmock_page.wait_for_visible("rest_detail_view")
    expect(netmock_page.detail_id).to_have_text("Post #42")
    expect(netmock_page.detail_body).to_contain_text("oxium://showcase/netmock/42")
