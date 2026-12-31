"""Page Object Model (POM) package for the Oxium Android Showcase suite."""

from .base_page import BasePage
from .controls_page import ControlsPage
from .graphql_page import GraphQlPage
from .netmock_page import NetMockPage
from .settings_page import SettingsPage
from .websocket_page import WebSocketPage

__all__ = [
    "BasePage",
    "ControlsPage",
    "GraphQlPage",
    "NetMockPage",
    "SettingsPage",
    "WebSocketPage",
]
