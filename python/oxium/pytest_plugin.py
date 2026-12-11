"""Pytest plugin (`pytest11` entry point) providing `app`/`net` fixtures and automatic Flight Recorder reporting."""

from __future__ import annotations

import os
from collections.abc import Generator
from typing import Any

import pytest

from oxium import AppDriver, NativeSession, NetworkController

_ACTIVE_SESSIONS_KEY = pytest.StashKey[list[NativeSession]]()
_CALL_REPORT_KEY = pytest.StashKey[pytest.TestReport]()


def pytest_configure(config: pytest.Config) -> None:
    config.stash[_ACTIVE_SESSIONS_KEY] = []


def pytest_addoption(parser: pytest.Parser) -> None:
    group = parser.getgroup("oxium", "Oxium Mobile Automation & Flight Reporter")
    group.addoption(
        "--oxium-target",
        action="store",
        default=os.environ.get("OXIUM_TARGET", "virtual"),
        help="Target mobile runtime: 'virtual' (default), 'android', or 'ios'",
    )
    group.addoption(
        "--oxium-config",
        action="store",
        default=os.environ.get("OXIUM_CONFIG", "oxium.toml"),
        help="Path to oxium.toml configuration file",
    )
    group.addoption(
        "--oxium-device",
        action="store",
        default=os.environ.get("OXIUM_DEVICE"),
        help="Android ADB serial or iOS XCTest daemon host:port",
    )
    group.addoption(
        "--oxium-report-dir",
        action="store",
        default=os.environ.get("OXIUM_REPORT_DIR"),
        help="Override [reporting].output_dir for HTML, JUnit XML, Perfetto, and failure screenshots",
    )


@pytest.hookimpl(hookwrapper=True)
def pytest_runtest_makereport(
    item: pytest.Item, call: pytest.CallInfo[Any]
) -> Generator[None, Any, None]:
    outcome = yield
    rep: pytest.TestReport = outcome.get_result()
    if rep.when == "call":
        item.stash[_CALL_REPORT_KEY] = rep


@pytest.fixture(scope="session")
def oxium_native_session(
    pytestconfig: pytest.Config,
) -> Generator[NativeSession, None, None]:
    target = pytestconfig.getoption("--oxium-target")
    config_path = pytestconfig.getoption("--oxium-config")
    device = pytestconfig.getoption("--oxium-device")
    report_dir = pytestconfig.getoption("--oxium-report-dir")
    session = NativeSession.connect(
        target=target,
        config_path=config_path,
        serial_or_addr=device,
        report_dir=report_dir,
    )
    pytestconfig.stash[_ACTIVE_SESSIONS_KEY].append(session)
    yield session
    session.flush_suite_reports()


@pytest.fixture()
def oxium_test_scope(
    request: pytest.FixtureRequest,
    oxium_native_session: NativeSession,
) -> Generator[NativeSession, None, None]:
    oxium_native_session.begin_test(request.node.nodeid)
    yield oxium_native_session

    rep = request.node.stash.get(_CALL_REPORT_KEY, None)
    passed = True if rep is None else rep.passed
    failure_msg = None if (rep is None or rep.passed) else str(rep.longreprtext)
    oxium_native_session.finish_test(passed, failure_msg)
    oxium_native_session.reset_test_scope()


@pytest.fixture()
def app(oxium_test_scope: NativeSession) -> AppDriver:
    return AppDriver(oxium_test_scope)


@pytest.fixture()
def net(oxium_test_scope: NativeSession) -> NetworkController:
    return NetworkController(oxium_test_scope)
