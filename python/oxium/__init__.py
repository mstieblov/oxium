"""Oxium: High-reliability Rust mobile automation & MITM WireMock SDK for Python."""

from __future__ import annotations

import importlib.metadata
import json
from dataclasses import dataclass, field
from typing import Any, overload

from oxium._oxium import NativeSession

try:
    __version__: str = importlib.metadata.version("oxium")
except importlib.metadata.PackageNotFoundError:
    __version__ = "0.0.0"

__all__ = [
    "__version__",
    "AppDriver",
    "ElementLocator",
    "LocatorAssertions",
    "NativeSession",
    "NetworkAssertions",
    "NetworkController",
    "StubAssertions",
    "StubBuilder",
    "StubHandle",
    "WsAssertions",
    "WsChannelHandle",
    "connect",
    "expect",
]


def connect(
    target: str | None = None,
    config_path: str | None = None,
    serial_or_addr: str | None = None,
    report_dir: str | None = None,
) -> tuple[AppDriver, NetworkController, NativeSession]:
    """Opens an Oxium mobile automation & MITM WireMock session."""
    native = NativeSession.connect(
        target=target,
        config_path=config_path,
        serial_or_addr=serial_or_addr,
        report_dir=report_dir,
    )
    return AppDriver(native), NetworkController(native), native


@dataclass(frozen=True)
class ElementLocator:
    """Zero-logic lazy element handle delegating atomic UI-settling actions to Rust."""

    _session: NativeSession
    _selector: dict[str, Any]

    def tap(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act({"op": "tap"}, timeout_ms=timeout_ms)

    def double_tap(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act({"op": "double_tap"}, timeout_ms=timeout_ms)

    def scroll_until_visible(
        self,
        *,
        max_swipes: int = 5,
        dx: int = 0,
        dy: int = -500,
        duration_ms: int = 250,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        return self._act(
            {
                "op": "scroll_until_visible",
                "max_swipes": max_swipes,
                "dx": dx,
                "dy": dy,
                "duration_ms": duration_ms,
            },
            timeout_ms=timeout_ms,
        )

    def focus_with_dpad(
        self,
        key: str = "dpad_down",
        *,
        max_steps: int = 15,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        """Moves Android TV / D-pad focus with `key` up to `max_steps` times until this element is focused."""
        return self._act(
            {
                "op": "focus_with_dpad",
                "key": key,
                "max_steps": int(max_steps),
            },
            timeout_ms=timeout_ms,
        )

    def long_press(
        self, duration_ms: int = 600, *, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        return self._act(
            {"op": "long_press", "duration_ms": duration_ms}, timeout_ms=timeout_ms
        )

    def type_text(
        self,
        text: str,
        *,
        clear_first: bool = True,
        ime_action: str | None = None,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        payload: dict[str, Any] = {
            "op": "type_text",
            "text": text,
            "clear_first": clear_first,
        }
        if ime_action is not None:
            payload["ime_action"] = ime_action
        return self._act(payload, timeout_ms=timeout_ms)

    def pinch(
        self,
        scale: float,
        *,
        duration_ms: int = 300,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        return self._act(
            {
                "op": "pinch",
                "scale_percent": max(10, int(round(scale * 100))),
                "duration_ms": int(duration_ms),
            },
            timeout_ms=timeout_ms,
        )

    def drag_to(
        self,
        target: ElementLocator,
        *,
        duration_ms: int = 400,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        return self._act(
            {
                "op": "drag_to",
                "target": target._selector,
                "duration_ms": int(duration_ms),
            },
            timeout_ms=timeout_ms,
        )

    def set_value(
        self, value: str | float | int, *, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        return self._act({"op": "set_value", "value": str(value)}, timeout_ms=timeout_ms)

    def info(self) -> dict[str, Any]:
        return json.loads(self._session.query_element_json(json.dumps(self._selector)))

    def text(self) -> str | None:
        return self.info().get("text")

    def is_visible(self) -> bool:
        return bool(self.info().get("visible", False))

    def is_enabled(self) -> bool:
        return bool(self.info().get("enabled", False))

    def is_checked(self) -> bool:
        return bool(self.info().get("checked", False))

    def count(self) -> int:
        return int(self.info().get("count", 0))

    def bounds(self) -> dict[str, int] | None:
        return self.info().get("bounds")

    def clear_text(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act({"op": "clear_text"}, timeout_ms=timeout_ms)

    def swipe(
        self,
        dx: int,
        dy: int,
        duration_ms: int = 250,
        *,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        return self._act(
            {"op": "swipe", "dx": dx, "dy": dy, "duration_ms": duration_ms},
            timeout_ms=timeout_ms,
        )

    def assert_visible(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "expect", "condition": "to_be_visible"}, timeout_ms=timeout_ms
        )

    def assert_not_visible(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "expect", "condition": "not_to_be_visible"}, timeout_ms=timeout_ms
        )

    def set_selection(
        self, start: int, end: int, *, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        return self._act(
            {"op": "set_selection", "start": int(start), "end": int(end)},
            timeout_ms=timeout_ms,
        )

    def copy(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "clipboard_action", "action": "copy"}, timeout_ms=timeout_ms
        )

    def cut(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "clipboard_action", "action": "cut"}, timeout_ms=timeout_ms
        )

    def paste(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "clipboard_action", "action": "paste"}, timeout_ms=timeout_ms
        )

    def expand(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "node_action", "action": "expand"}, timeout_ms=timeout_ms
        )

    def collapse(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "node_action", "action": "collapse"}, timeout_ms=timeout_ms
        )

    def dismiss(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "node_action", "action": "dismiss"}, timeout_ms=timeout_ms
        )

    def select(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "node_action", "action": "select"}, timeout_ms=timeout_ms
        )

    def scroll_forward(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "node_action", "action": "scroll_forward"}, timeout_ms=timeout_ms
        )

    def scroll_backward(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act(
            {"op": "node_action", "action": "scroll_backward"}, timeout_ms=timeout_ms
        )

    def custom_action(
        self, action_label: str, *, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        return self._act(
            {"op": "custom_action", "action_label": action_label},
            timeout_ms=timeout_ms,
        )

    def _act(
        self, action: dict[str, Any], *, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        raw = self._session.act_json(
            json.dumps(self._selector),
            json.dumps(action),
            timeout_ms,
        )
        return json.loads(raw)


class AppDriver:
    """Cross-platform mobile UI driver (Android Views/Compose, iOS UIKit/SwiftUI, React Native)."""

    def __init__(self, session: NativeSession) -> None:
        self._session = session

    @property
    def device_id(self) -> str:
        return self._session.device_id

    @property
    def platform(self) -> str:
        return self._session.platform

    @property
    def os_version(self) -> str:
        return self._session.os_version

    @property
    def screen_width(self) -> int:
        return self._session.screen_width

    @property
    def screen_height(self) -> int:
        return self._session.screen_height

    @property
    def agent_version(self) -> str:
        return self._session.agent_version

    def screenshot(self, save_path: str | None = None) -> bytes:
        """Captures a live PNG screenshot from the device (optionally saving to `save_path`)."""
        return self._session.screenshot(save_path)

    def install(self, app_path: str) -> None:
        """Installs an `.apk` (Android) or `.app` bundle (iOS Simulator) onto the active device."""
        self._session.install_app(app_path)

    def launch(self, app_id: str | None = None, *, args: list[str] | None = None) -> None:
        """Cold-launches or foregrounds the target app (`package` or `bundle_id`)."""
        self._session.launch_app(app_id, args=args)

    def terminate(self, app_id: str | None = None) -> None:
        """Force-stops / terminates the target app."""
        self._session.terminate_app(app_id)

    def clear_state(self, app_id: str | None = None) -> None:
        """Clears app data/permissions and resets to a clean cold-launch state."""
        self._session.clear_app_state(app_id)

    def open_deep_link(self, url: str) -> None:
        """Opens a custom URI scheme (`myapp://...`), Universal/App Link, or Expo route (`exp://.../--/...`)."""
        self._session.open_deep_link(url)

    def grant_permission(self, permission: str, app_id: str | None = None) -> None:
        """Grants a runtime permission (`android.permission.*` on Android, `simctl privacy` service on iOS)."""
        self._session.grant_permission(permission, app_id)

    def revoke_permission(self, permission: str, app_id: str | None = None) -> None:
        """Revokes a runtime permission."""
        self._session.revoke_permission(permission, app_id)

    def reset_permissions(
        self, app_id: str | None = None, *, service: str | None = None
    ) -> None:
        """Resets runtime permissions for the app (all permissions on Android; optional specific service on iOS)."""
        self._session.reset_permissions(app_id, service)

    def set_orientation(self, orientation: str) -> None:
        """Sets device orientation (`portrait`, `landscape`, `landscape_left`, `portrait_upside_down`, `landscape_right`)."""
        self._session.set_orientation(orientation)

    def get_orientation(self) -> str:
        """Reads the current device orientation."""
        return self._session.get_orientation()

    def push_file(
        self, local_path: str, remote_path: str, *, app_id: str | None = None
    ) -> None:
        """Pushes a local file to `remote_path` on the device (or app data container on iOS Simulator)."""
        self._session.push_file(local_path, remote_path, app_id)

    def pull_file(
        self, remote_path: str, local_path: str, *, app_id: str | None = None
    ) -> None:
        """Pulls `remote_path` from the device to `local_path` on the host."""
        self._session.pull_file(remote_path, local_path, app_id)

    def add_media(self, local_path: str, *, remote_dir: str | None = None) -> str:
        """Seeds a photo/video into the device gallery (`MediaStore` on Android, `simctl addmedia` on iOS Simulator)."""
        return self._session.add_media(local_path, remote_dir)

    def send_to_background(
        self, duration_ms: int | None = None, *, app_id: str | None = None
    ) -> None:
        """Sends the app to the background and optionally resumes it after `duration_ms`."""
        self._session.send_to_background(duration_ms, app_id)

    def activate(self, app_id: str | None = None) -> None:
        """Brings an installed or backgrounded app to the foreground."""
        self._session.activate_app(app_id)

    def uninstall(self, app_id: str | None = None) -> None:
        """Uninstalls the target app."""
        self._session.uninstall_app(app_id)

    def is_installed(self, app_id: str | None = None) -> bool:
        """Returns `True` if `app_id` (or the configured app) is installed."""
        return self._session.is_app_installed(app_id)

    def app_state(self, app_id: str | None = None) -> str:
        """Returns `'not_installed'`, `'not_running'`, `'running_in_background'`, or `'running_in_foreground'`."""
        return self._session.get_app_state(app_id)

    def set_appearance(self, mode: str) -> None:
        """Sets device UI appearance (`'dark'` or `'light'`)."""
        self._session.set_appearance(mode)

    def set_font_scale(self, scale: float) -> None:
        """Sets accessibility font scale (e.g. `1.0`, `1.5`, `2.0`)."""
        self._session.set_font_scale(scale)

    def set_locale(self, locale: str) -> None:
        """Sets device locale (e.g. `'fr-FR'`)."""
        self._session.set_locale(locale)

    def set_timezone(self, tz: str) -> None:
        """Sets device timezone (e.g. `'America/New_York'`)."""
        self._session.set_timezone(tz)

    def set_location(self, lat: float, lon: float) -> None:
        """Sets simulated GPS coordinates."""
        self._session.set_location(lat, lon)

    def clear_location(self) -> None:
        """Clears simulated GPS coordinates."""
        self._session.clear_location()

    def send_push_notification(
        self, payload: str | dict[str, Any], *, app_id: str | None = None
    ) -> None:
        """Sends a simulated push notification JSON payload."""
        raw = payload if isinstance(payload, str) else json.dumps(payload)
        self._session.send_push_notification(raw, app_id)

    def open_notifications(self) -> None:
        """Expands the system notification shade."""
        self._session.open_notifications()

    def lock(self) -> None:
        self._session.lock_device()

    def unlock(self) -> None:
        self._session.unlock_device()

    def set_battery(self, level: int, *, charging: bool = False) -> None:
        self._session.set_battery(int(level), charging)

    def set_connectivity(
        self,
        *,
        wifi: bool | None = None,
        cellular: bool | None = None,
        airplane: bool | None = None,
    ) -> None:
        self._session.set_connectivity(wifi, cellular, airplane)

    def set_biometric_enrolled(self, enrolled: bool) -> None:
        self._session.set_biometric_enrolled(enrolled)

    def biometric_match(self, *, success: bool = True) -> None:
        self._session.biometric_match(success)

    def set_clipboard(self, text: str) -> None:
        self._session.set_clipboard(text)

    def get_clipboard(self) -> str:
        return self._session.get_clipboard()

    def is_keyboard_visible(self) -> bool:
        return self._session.is_keyboard_visible()

    def hide_keyboard(self) -> None:
        self._session.hide_keyboard()

    def tap_at(self, x: int, y: int, *, timeout_ms: int | None = None) -> dict[str, Any]:
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__coord__"}),
            json.dumps({"op": "tap_at", "x": int(x), "y": int(y)}),
            timeout_ms,
        )
        return json.loads(raw)

    def long_press_at(
        self, x: int, y: int, *, duration_ms: int = 600, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__coord__"}),
            json.dumps(
                {
                    "op": "long_press_at",
                    "x": int(x),
                    "y": int(y),
                    "duration_ms": int(duration_ms),
                }
            ),
            timeout_ms,
        )
        return json.loads(raw)

    def swipe_at(
        self,
        x1: int,
        y1: int,
        x2: int,
        y2: int,
        *,
        duration_ms: int = 300,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__coord__"}),
            json.dumps(
                {
                    "op": "swipe_at",
                    "x1": int(x1),
                    "y1": int(y1),
                    "x2": int(x2),
                    "y2": int(y2),
                    "duration_ms": int(duration_ms),
                }
            ),
            timeout_ms,
        )
        return json.loads(raw)

    def contexts(self) -> list[str]:
        return self._session.list_contexts()

    def switch_context(self, context: str) -> None:
        self._session.switch_context(context)

    def to_match_screenshot(
        self, baseline_path: str, *, max_diff_ratio: float = 0.01
    ) -> float:
        return self._session.compare_screenshot_baseline(baseline_path, max_diff_ratio)

    def press_back(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        """Executes an atomic quiescence-gated system Back navigation."""
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__system_back__"}),
            json.dumps({"op": "press_back"}),
            timeout_ms,
        )
        return json.loads(raw)

    def press_key(
        self,
        key: str,
        *,
        duration_ms: int | None = None,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        """Injects a hardware/remote key (e.g. `dpad_up`, `dpad_down`, `dpad_center`, `home`, `stem_primary`, `wakeup`)."""
        payload: dict[str, Any] = {"op": "press_key", "key": key}
        if duration_ms is not None:
            payload["duration_ms"] = int(duration_ms)
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__device_key__"}),
            json.dumps(payload),
            timeout_ms,
        )
        return json.loads(raw)

    def wake_up(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        """Wakes a sleeping Android / Wear OS screen (`KEYCODE_WAKEUP`)."""
        return self.press_key("wakeup", timeout_ms=timeout_ms)

    def rotary_scroll(
        self, delta: int, *, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        """Injects a Wear OS rotary crown/bezel scroll using Android `AXIS_SCROLL` polarity (`delta > 0` up / toward top, `< 0` down / toward bottom)."""
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__rotary_scroll__"}),
            json.dumps({"op": "rotary_scroll", "delta": int(delta)}),
            timeout_ms,
        )
        return json.loads(raw)

    def perform_global_action(self, action: str) -> bool:
        """Executes a `UiAutomation.performGlobalAction` (e.g. `back`, `home`, `recents`, `notifications`, `quick_settings`, `power_dialog`, `toggle_split_screen`, `lock_screen`, `take_screenshot`, `dismiss_notification_shade`)."""
        return self._session.perform_global_action(action)

    def clear_cache(self) -> bool:
        """Clears Android's `UiAutomation` accessibility node cache (API 33+)."""
        return self._session.clear_cache()

    def find_focus(self, kind: str = "input") -> dict[str, Any]:
        """Returns the currently focused element via `UiAutomation.findFocus` (`input` or `accessibility`)."""
        return json.loads(self._session.find_focus_json(kind))

    def set_service_config(self, config: dict[str, Any]) -> dict[str, Any]:
        """Dynamically updates `AccessibilityServiceInfo` flags, `event_types_mask`, and `stream_events`."""
        return json.loads(self._session.set_service_config_json(json.dumps(config)))

    def wait_for_idle(
        self, *, idle_timeout_ms: int = 250, timeout_ms: int = 5000
    ) -> bool:
        """Waits for Android accessibility event stream idleness (`UiAutomation.waitForIdle`)."""
        return self._session.wait_for_idle(idle_timeout_ms, timeout_ms)

    def set_rotation(self, rotation: str) -> bool:
        """Freezes or unfreezes screen rotation via `UiAutomation.setRotation` (`freeze_0`, `freeze_90`, `freeze_180`, `freeze_270`, `freeze_current`, `unfreeze`)."""
        return self._session.set_rotation(rotation)

    def frame_stats(
        self, op: str, *, window_id: int | None = None
    ) -> dict[str, Any]:
        """Gets or clears frame stats (`get_animation`, `clear_animation`, `get_content`, `clear_content`)."""
        return json.loads(self._session.frame_stats_json(op, window_id))

    def execute_and_wait_for_event(
        self,
        event_filter: dict[str, Any],
        *,
        timeout_ms: int = 5000,
        selector: dict[str, Any] | None = None,
        action: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        """Runs an optional inline action and waits for a matching `AccessibilityEvent`."""
        sel_json = json.dumps(selector) if selector is not None else None
        act_json = json.dumps(action) if action is not None else None
        return json.loads(
            self._session.execute_and_wait_for_event_json(
                json.dumps(event_filter), timeout_ms, sel_json, act_json
            )
        )

    def take_accessibility_events(self) -> list[dict[str, Any]]:
        """Drains unsolicited `AccessibilityEvent` records received while `stream_events` is enabled."""
        return json.loads(self._session.take_accessibility_events_json())

    def list_displays(self) -> list[dict[str, Any]]:
        """Lists windows across all displays (`UiAutomation.getWindowsOnAllDisplays`)."""
        return json.loads(self._session.list_displays_json())

    def grant_permission_as_user(
        self, permission: str, user_id: int, app_id: str | None = None
    ) -> None:
        """Grants a runtime permission for a specific Android user/work profile."""
        self._session.grant_permission_as_user(permission, user_id, app_id)

    def revoke_permission_as_user(
        self, permission: str, user_id: int, app_id: str | None = None
    ) -> None:
        """Revokes a runtime permission for a specific Android user/work profile."""
        self._session.revoke_permission_as_user(permission, user_id, app_id)

    def press_key_combo(
        self,
        key: str,
        meta_state: int,
        *,
        duration_ms: int | None = None,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        """Injects a key press with an Android `KeyEvent` `meta_state` bitmask (e.g. `META_CTRL_ON`)."""
        payload: dict[str, Any] = {
            "op": "press_key_combo",
            "key": key,
            "meta_state": int(meta_state),
        }
        if duration_ms is not None:
            payload["duration_ms"] = int(duration_ms)
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__device_key__"}),
            json.dumps(payload),
            timeout_ms,
        )
        return json.loads(raw)

    def multi_touch_gesture(
        self,
        strokes: list[dict[str, Any]],
        *,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        """Injects an arbitrary multi-finger touch gesture (`strokes=[{'points': [{'x': ..., 'y': ..., 't_ms': ...}]}]`)."""
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__gesture__"}),
            json.dumps({"op": "multi_touch_gesture", "strokes": strokes}),
            timeout_ms,
        )
        return json.loads(raw)

    def stylus_tap(
        self,
        x: int,
        y: int,
        *,
        pressure_percent: int | None = None,
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        """Injects a stylus tap (`TOOL_TYPE_STYLUS`, `SOURCE_STYLUS`)."""
        payload: dict[str, Any] = {"op": "stylus_tap", "x": int(x), "y": int(y)}
        if pressure_percent is not None:
            payload["pressure_percent"] = int(pressure_percent)
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__stylus__"}),
            json.dumps(payload),
            timeout_ms,
        )
        return json.loads(raw)

    def hover_at(
        self, x: int, y: int, *, timeout_ms: int | None = None
    ) -> dict[str, Any]:
        """Injects a mouse/pointer hover move event (`ACTION_HOVER_MOVE`, `SOURCE_MOUSE`)."""
        raw = self._session.act_json(
            json.dumps({"kind": "test_id", "value": "__hover__"}),
            json.dumps({"op": "hover_at", "x": int(x), "y": int(y)}),
            timeout_ms,
        )
        return json.loads(raw)

    def id(self, test_id: str) -> ElementLocator:
        """Matches React Native `testID`, Android `resource-id` / Compose `testTag`, or iOS `accessibilityIdentifier`."""
        return ElementLocator(self._session, {"kind": "test_id", "value": test_id})

    def text(self, exact_text: str) -> ElementLocator:
        return ElementLocator(self._session, {"kind": "text", "value": exact_text})

    def text_contains(self, substring: str) -> ElementLocator:
        return ElementLocator(
            self._session, {"kind": "text_contains", "value": substring}
        )

    def label(self, accessibility_label: str) -> ElementLocator:
        return ElementLocator(
            self._session, {"kind": "label", "value": accessibility_label}
        )

    def placeholder(self, hint_text: str) -> ElementLocator:
        return ElementLocator(
            self._session, {"kind": "placeholder", "value": hint_text}
        )

    def role(self, role_name: str, *, text: str | None = None) -> ElementLocator:
        base: dict[str, Any] = {"kind": "role", "value": role_name.lower()}
        if text is not None:
            base = {
                "kind": "all",
                "value": [base, {"kind": "text", "value": text}],
            }
        return ElementLocator(self._session, base)


@dataclass(frozen=True)
class StubHandle:
    """Reference to a registered WireMock stub inside Oxium's Rust MITM engine."""

    _session: NativeSession
    stub_id: str

    @property
    def call_count(self) -> int:
        return self._session.stub_call_count(self.stub_id)


@dataclass(frozen=True)
class WsChannelHandle:
    """Interactive handle to a mocked `ws://` or `wss://` WebSocket channel inside Oxium's MITM engine."""

    _session: NativeSession
    channel_id: str
    url_path: str

    def push_text(self, text: str) -> None:
        """Pushes a real-time server text frame to connected mobile WebSocket clients (or buffers until connect)."""
        self._session.ws_push_text(self.channel_id, text)

    def push_json(self, payload: Any) -> None:
        """Serializes `payload` as JSON and pushes it immediately over the mocked WebSocket."""
        self._session.ws_push_text(self.channel_id, json.dumps(payload))

    def auto_reply(self, when_contains: str, reply_payload: str | dict[str, Any]) -> WsChannelHandle:
        rendered = (
            reply_payload
            if isinstance(reply_payload, str)
            else json.dumps(reply_payload)
        )
        self._session.ws_add_auto_reply(self.channel_id, when_contains, rendered)
        return self

    def close(self) -> None:
        self._session.ws_close(self.channel_id)


@dataclass
class StubBuilder:
    """Fluent builder for dynamic single-response or stateful sequence WireMock stubs."""

    _session: NativeSession
    method: str
    url_path: str
    host: str | None = None
    _sequence: list[dict[str, Any]] = field(default_factory=list)

    def then_respond(
        self,
        status: int = 200,
        *,
        json_body: Any | None = None,
        body: str | None = None,
        headers: dict[str, str] | None = None,
        delay_ms: int = 0,
    ) -> StubBuilder:
        step: dict[str, Any] = {
            "status": status,
            "headers": headers or {},
            "fixedDelayMilliseconds": delay_ms,
        }
        if json_body is not None:
            step["jsonBody"] = json_body
        elif body is not None:
            step["body"] = body
        self._sequence.append(step)
        return self

    def register(self) -> StubHandle:
        request_pat: dict[str, Any] = {
            "method": self.method.upper(),
            "urlPath": self.url_path,
        }
        if self.host:
            request_pat["host"] = self.host

        if not self._sequence:
            self.then_respond(200, json_body={})

        mapping: dict[str, Any] = {
            "priority": 1,
            "request": request_pat,
            "response": self._sequence[0],
        }
        if len(self._sequence) > 1:
            mapping["responseSequence"] = self._sequence

        stub_id = self._session.register_stub_json(json.dumps(mapping))
        return StubHandle(self._session, stub_id)


class NetworkController:
    """Controls Oxium's per-device embedded Rust MITM proxy & WireMock stubbing engine."""

    def __init__(self, session: NativeSession) -> None:
        self._session = session

    @property
    def proxy_url(self) -> str:
        return self._session.proxy_url

    def set_mode(self, mode: str) -> None:
        """Sets proxy mode: `'passthrough'`, `'hybrid'`, or `'hermetic'`."""
        self._session.set_network_mode(mode)

    def add_passthrough_host(self, host_pattern: str) -> None:
        """Bypasses TLS MITM termination for cert-pinned domains (exact host or `*.domain.tld`)."""
        self._session.add_passthrough_host(host_pattern)

    def ignore_idle_url(self, pattern: str) -> None:
        """Excludes a URL or path pattern (supports `*` wildcards) from the network quiescence gate for the current test."""
        self._session.add_idle_ignore_url(pattern)

    def load_wiremock_dir(self, path: str) -> int:
        return self._session.load_wiremock_dir(path)

    def set_conditions(
        self,
        *,
        offline: bool = False,
        latency_ms: int = 0,
        download_kbps: int | None = None,
        upload_kbps: int | None = None,
        packet_loss_percent: int = 0,
    ) -> None:
        self._session.set_network_conditions(
            offline, latency_ms, download_kbps, upload_kbps, packet_loss_percent
        )

    def clear_conditions(self) -> None:
        self._session.clear_network_conditions()

    def stub(
        self,
        method: str,
        url_path: str,
        *,
        status: int | None = None,
        json_body: Any | None = None,
        body: str | None = None,
        host: str | None = None,
        delay_ms: int = 0,
    ) -> StubHandle:
        """Registers an immediate single-response WireMock stub in one call."""
        builder = StubBuilder(self._session, method=method, url_path=url_path, host=host)
        builder.then_respond(
            status=200 if status is None else status,
            json_body=json_body,
            body=body,
            delay_ms=delay_ms,
        )
        return builder.register()

    def sequence(
        self, method: str, url_path: str, *, host: str | None = None
    ) -> StubBuilder:
        """Creates a stateful multi-step response sequence (e.g., 503 -> 200 retry testing)."""
        return StubBuilder(self._session, method=method, url_path=url_path, host=host)

    def exchanges(self) -> list[dict[str, Any]]:
        return json.loads(self._session.captured_exchanges_json())

    def ws(self, url_path: str, *, host: str | None = None) -> WsChannelHandle:
        """Registers an interactive `ws://` / `wss://` mock channel for deterministic server-push testing."""
        cid = self._session.register_ws_channel(url_path, host)
        return WsChannelHandle(self._session, cid, url_path)

    def ws_frames(self) -> list[dict[str, Any]]:
        """Returns all recorded inbound and outbound `ws://` / `wss://` frames."""
        return json.loads(self._session.captured_ws_frames_json())

    def assert_called(
        self, method: str, url_path: str, *, times: int | None = None
    ) -> None:
        NetworkAssertions(self, timeout_ms=None).to_have_called(
            method, url_path, times=times
        )


@dataclass(frozen=True)
class LocatorAssertions:
    """Playwright-style auto-retrying UI assertions executed inside Rust's 3-frame XXH3 quiescence loop."""

    _locator: ElementLocator
    _timeout_ms: int | None = None

    def to_be_visible(self) -> dict[str, Any]:
        return self._check({"condition": "to_be_visible"})

    def not_to_be_visible(self) -> dict[str, Any]:
        return self._check({"condition": "not_to_be_visible"})

    def to_be_enabled(self) -> dict[str, Any]:
        return self._check({"condition": "to_be_enabled"})

    def to_be_disabled(self) -> dict[str, Any]:
        return self._check({"condition": "to_be_disabled"})

    def to_be_checked(self) -> dict[str, Any]:
        return self._check({"condition": "to_be_checked"})

    def not_to_be_checked(self) -> dict[str, Any]:
        return self._check({"condition": "not_to_be_checked"})

    def to_be_focused(self) -> dict[str, Any]:
        return self._check({"condition": "to_be_focused"})

    def to_have_text(self, expected: str) -> dict[str, Any]:
        return self._check({"condition": "to_have_text", "expected": expected})

    def to_contain_text(self, substring: str) -> dict[str, Any]:
        return self._check({"condition": "to_contain_text", "substring": substring})

    def to_match_text(self, pattern: str) -> dict[str, Any]:
        return self._check({"condition": "to_match_text", "pattern": pattern})

    def to_have_count(self, count: int) -> dict[str, Any]:
        return self._check({"condition": "to_have_count", "count": count})

    def _check(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._locator._act(
            {"op": "expect", **payload}, timeout_ms=self._timeout_ms
        )


@dataclass(frozen=True)
class StubAssertions:
    """Auto-retrying WireMock stub call assertions executed inside Rust."""

    _stub: StubHandle
    _timeout_ms: int | None = None

    def to_have_been_called(
        self, *, times: int | None = None, min_times: int | None = None
    ) -> None:
        exp: dict[str, Any] = {
            "kind": "stub_called",
            "stub_id": self._stub.stub_id,
            "times": times,
            "min_times": min_times,
        }
        self._stub._session.expect_network_json(json.dumps(exp), self._timeout_ms)


@dataclass(frozen=True)
class NetworkAssertions:
    """Auto-retrying MITM proxy & WireMock traffic assertions executed inside Rust."""

    _net: NetworkController
    _timeout_ms: int | None = None

    def to_have_called(
        self,
        method: str,
        url_path: str,
        *,
        times: int | None = None,
        status: int | None = None,
    ) -> None:
        exp: dict[str, Any] = {
            "kind": "endpoint_called",
            "method": method.upper(),
            "url_path": url_path,
            "times": times,
            "status": status,
        }
        self._net._session.expect_network_json(json.dumps(exp), self._timeout_ms)

    def to_have_no_unmocked_requests(self) -> None:
        self._net._session.expect_network_json(
            json.dumps({"kind": "no_unmocked_requests"}), self._timeout_ms
        )


@dataclass(frozen=True)
class WsAssertions:
    """Auto-retrying WebSocket (`ws://` / `wss://`) assertions executed inside Rust."""

    _ws: WsChannelHandle
    _timeout_ms: int | None = None

    def to_be_connected(self, *, min_connections: int = 1) -> None:
        self._ws._session.expect_network_json(
            json.dumps(
                {
                    "kind": "ws_connected",
                    "channel_id": self._ws.channel_id,
                    "min_connections": min_connections,
                }
            ),
            self._timeout_ms,
        )

    def to_have_received_text(
        self,
        exact: str | None = None,
        *,
        contains: str | None = None,
        times: int | None = None,
    ) -> None:
        self._ws._session.expect_network_json(
            json.dumps(
                {
                    "kind": "ws_received_text",
                    "channel_id": self._ws.channel_id,
                    "exact": exact,
                    "contains": contains,
                    "times": times,
                }
            ),
            self._timeout_ms,
        )

    def to_have_received_json(self, expected: dict[str, Any] | list[Any]) -> None:
        self._ws._session.expect_network_json(
            json.dumps(
                {
                    "kind": "ws_received_json",
                    "channel_id": self._ws.channel_id,
                    "expected": expected,
                }
            ),
            self._timeout_ms,
        )

    def to_be_closed(self) -> None:
        self._ws._session.expect_network_json(
            json.dumps({"kind": "ws_closed", "channel_id": self._ws.channel_id}),
            self._timeout_ms,
        )


@overload
def expect(
    target: ElementLocator, *, timeout_ms: int | None = None
) -> LocatorAssertions: ...
@overload
def expect(target: StubHandle, *, timeout_ms: int | None = None) -> StubAssertions: ...
@overload
def expect(
    target: WsChannelHandle, *, timeout_ms: int | None = None
) -> WsAssertions: ...
@overload
def expect(
    target: NetworkController, *, timeout_ms: int | None = None
) -> NetworkAssertions: ...


def expect(
    target: ElementLocator | StubHandle | WsChannelHandle | NetworkController,
    *,
    timeout_ms: int | None = None,
) -> LocatorAssertions | StubAssertions | WsAssertions | NetworkAssertions:
    """Playwright-style auto-retrying mobile UI, WireMock, and WebSocket assertion entry point."""
    if isinstance(target, ElementLocator):
        return LocatorAssertions(target, timeout_ms)
    if isinstance(target, StubHandle):
        return StubAssertions(target, timeout_ms)
    if isinstance(target, WsChannelHandle):
        return WsAssertions(target, timeout_ms)
    if isinstance(target, NetworkController):
        return NetworkAssertions(target, timeout_ms)
    raise TypeError(
        f"Unsupported expect() target: {type(target).__name__} "
        "(expected ElementLocator, StubHandle, WsChannelHandle, or NetworkController)"
    )
