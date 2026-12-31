"""Shared pytest fixtures for the Oxium Android Showcase POM suite."""

from __future__ import annotations

from pathlib import Path

import pytest

from oxium import AppDriver, NativeSession, expect

from pages import (
    ControlsPage,
    GraphQlPage,
    NetMockPage,
    SettingsPage,
    WebSocketPage,
)

APP_ID = "dev.oxium.showcase"
APK_PATH = Path(__file__).resolve().parent.parent / "app" / "build" / "outputs" / "apk" / "debug" / "app-debug.apk"


@pytest.fixture(scope="session", autouse=True)
def install_and_launch_app(oxium_native_session: NativeSession) -> None:
    """Installs the showcase debug APK (Android) and launches the app once per session."""
    if oxium_native_session.platform == "android":
        if APK_PATH.exists():
            oxium_native_session.install_app(str(APK_PATH))
    oxium_native_session.launch_app(APP_ID)


@pytest.fixture(autouse=True)
def reset_showcase_state(app: AppDriver) -> None:
    """Ensures every test starts on the Controls tab with a clean UI state."""
    # Dismiss transient Android OS boot ANR dialogs on slower CI emulators.
    if app.id("android:id/aerr_wait").is_visible():
        app.id("android:id/aerr_wait").tap()
    elif app.id("android:id/aerr_close").is_visible():
        app.id("android:id/aerr_close").tap()

    if app.id("rest_detail_back_btn").is_visible():
        app.id("rest_detail_back_btn").tap()
    elif app.id("gql_detail_back_btn").is_visible():
        app.id("gql_detail_back_btn").tap()

    if not app.id("nav_tab_settings").is_visible():
        app.launch(APP_ID)

    SettingsPage(app).open().reset_app_state()
    expect(app.id("controls_header")).to_be_visible()


@pytest.fixture()
def controls_page(app: AppDriver) -> ControlsPage:
    return ControlsPage(app)


@pytest.fixture()
def netmock_page(app: AppDriver) -> NetMockPage:
    return NetMockPage(app)


@pytest.fixture()
def graphql_page(app: AppDriver) -> GraphQlPage:
    return GraphQlPage(app)


@pytest.fixture()
def websocket_page(app: AppDriver) -> WebSocketPage:
    return WebSocketPage(app)


@pytest.fixture()
def settings_page(app: AppDriver) -> SettingsPage:
    return SettingsPage(app)
