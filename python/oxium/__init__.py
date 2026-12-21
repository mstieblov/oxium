"""Oxium: High-reliability Rust mobile automation & MITM WireMock SDK for Python."""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import Any, overload

from oxium._oxium import NativeSession

__all__ = [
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
        timeout_ms: int | None = None,
    ) -> dict[str, Any]:
        return self._act(
            {"op": "type_text", "text": text, "clear_first": clear_first},
            timeout_ms=timeout_ms,
        )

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

    def screenshot(self, save_path: str | None = None) -> bytes:
        """Captures a live PNG screenshot from the device (optionally saving to `save_path`)."""
        return self._session.screenshot(save_path)

    def install(self, app_path: str) -> None:
        """Installs an `.apk` (Android) or `.app` bundle (iOS Simulator) onto the active device."""
        self._session.install_app(app_path)

    def launch(self, app_id: str | None = None) -> None:
        """Cold-launches or foregrounds the target app (`package` or `bundle_id`)."""
        self._session.launch_app(app_id)

    def terminate(self, app_id: str | None = None) -> None:
        """Force-stops / terminates the target app."""
        self._session.terminate_app(app_id)

    def clear_state(self, app_id: str | None = None) -> None:
        """Clears app data/permissions and resets to a clean cold-launch state."""
        self._session.clear_app_state(app_id)

    def open_deep_link(self, url: str) -> None:
        """Opens a custom URI scheme (`myapp://...`), Universal/App Link, or Expo route (`exp://.../--/...`)."""
        self._session.open_deep_link(url)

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

    def load_wiremock_dir(self, path: str) -> int:
        return self._session.load_wiremock_dir(path)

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
