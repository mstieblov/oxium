"""Oxium: High-reliability Rust mobile automation & MITM WireMock SDK for Python."""

from __future__ import annotations

import json
from dataclasses import dataclass, field
from typing import Any

from oxium._oxium import NativeSession

__all__ = [
    "AppDriver",
    "ElementLocator",
    "NativeSession",
    "NetworkController",
    "StubBuilder",
    "StubHandle",
    "connect",
]


def connect(
    target: str = "virtual",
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
        return self._act({"op": "assert_visible"}, timeout_ms=timeout_ms)

    def assert_not_visible(self, *, timeout_ms: int | None = None) -> dict[str, Any]:
        return self._act({"op": "assert_not_visible"}, timeout_ms=timeout_ms)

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

    def assert_called(
        self, method: str, url_path: str, *, times: int | None = None
    ) -> list[dict[str, Any]]:
        method_up = method.upper()
        matched = [
            ex
            for ex in self.exchanges()
            if ex["method"].upper() == method_up
            and ex["path_and_query"].split("?", 1)[0] == url_path
        ]
        if times is not None and len(matched) != times:
            raise AssertionError(
                f"Expected {method_up} {url_path} to be called {times} time(s), "
                f"got {len(matched)}"
            )
        if times is None and not matched:
            raise AssertionError(
                f"Expected {method_up} {url_path} to be called at least once, got 0 calls"
            )
        return matched
