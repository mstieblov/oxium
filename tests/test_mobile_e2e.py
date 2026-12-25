"""End-to-end verification of Oxium's Python SDK, Rust binary UI arena, MITM WireMock, and Recorder."""

from __future__ import annotations

import json
import urllib.error
import urllib.request

from oxium import AppDriver, NativeSession, NetworkController, expect


def test_cross_platform_login_and_stateful_payment_retry(
    app: AppDriver,
    net: NetworkController,
) -> None:
    """Verifies static WireMock JSON mappings + dynamic stateful sequence (503 -> 200) + 3-frame UI settling."""
    # `POST /v1/auth/login` is served automatically from `tests/mocks/mappings/auth_login.json` via `oxium.toml`!
    payment_stub = (
        net.sequence("POST", "/v2/payments")
        .then_respond(503, json_body={"error": "temporary_gateway_timeout"})
        .then_respond(200, json_body={"message": "Payment confirmed"})
        .register()
    )

    # Android resource-id (`com.example.shop:id/email_input`) normalized via `app.id("email_input")`
    res = app.id("email_input").type_text("qa@oxium.dev")
    assert res["settled_frames"] >= 3

    # React Native `testID` (`login_submit_btn`) tapped atomically after layout settles
    app.id("login_submit_btn").tap()

    # Dashboard renders mocked WireMock JSON response — verified with Rust-backed `expect(...)`!
    expect(app.id("dashboard_greeting")).to_have_text("Hello, Enterprise QA")
    expect(app.id("account_balance")).to_contain_text("18,750")
    expect(app.id("account_balance")).to_match_text(r"^\$[0-9,]+\.\d{2}$")
    expect(app.role("list_item")).to_have_count(3)

    # Toggle switch and verify checked state auto-retrying expectations
    expect(app.id("biometric_switch")).not_to_be_checked()
    app.id("biometric_switch").tap()
    expect(app.id("biometric_switch")).to_be_checked()

    # Tap Pay Now -> mobile client hits 503 first, retries, receives 200 -> UI displays confirmation
    expect(app.role("button", text="Pay Now")).to_be_enabled()
    app.role("button", text="Pay Now").tap()
    expect(app.text("Payment confirmed")).to_be_visible()

    expect(payment_stub).to_have_been_called(times=2)
    expect(net).to_have_called("POST", "/v1/auth/login", times=1, status=200)
    expect(net).to_have_called("POST", "/v2/payments", times=2)
    expect(net).to_have_no_unmocked_requests()

    # Live WebSocket (`ws://` / `wss://`) server-push UI update & bidirectional client ACK!
    ws = net.ws("/v1/orders/stream")
    app.id("track_live_order_btn").tap()
    expect(ws).to_be_connected()

    ws.push_json({"order_id": "ORD-42", "status": "DRIVER_ARRIVED"})
    expect(app.id("live_order_banner")).to_have_text("Order ORD-42: DRIVER_ARRIVED")
    expect(ws).to_have_received_json({"type": "ACK", "order_id": "ORD-42"})
    ws.close()
    expect(ws).to_be_closed()
    assert len(net.ws_frames()) >= 2


def test_hermetic_mode_blocks_unmocked_outbound_calls(
    net: NetworkController,
) -> None:
    """Verifies hermetic CI mode blocks unexpected external API leaks with status 599 + stub suggestion."""
    net.set_mode("hermetic")
    proxy_handler = urllib.request.ProxyHandler({"http": net.proxy_url})
    opener = urllib.request.build_opener(proxy_handler)

    try:
        opener.open("http://api.unmocked-analytics.io/v1/track", timeout=3)
        raise AssertionError("Expected HTTP 599 in hermetic mode")
    except urllib.error.HTTPError as exc:
        assert exc.code == 599
        payload = json.loads(exc.read().decode("utf-8"))
        assert payload["error"] == "oxium_hermetic_unmocked_request"
        assert payload["suggested_wiremock_stub"]["request"]["url"] == "/v1/track"
    finally:
        net.set_mode("hybrid")


def test_causal_recorder_correlates_taps_and_redacts_wiremock_stubs(
    oxium_test_scope: NativeSession,
    app: AppDriver,
    net: NetworkController,
) -> None:
    """Verifies Oxium's Causal Recorder correlates raw screen taps with MITM traffic into pytest + WireMock JSON."""
    # Re-open a fresh virtual session on Login screen for recording
    fresh = NativeSession.connect(target="virtual")
    fresh_net = NetworkController(fresh)
    fresh_net.stub(
        "POST",
        "/v1/auth/login",
        status=200,
        json_body={"user": "Recorded User", "balance": "$500.00"},
    )

    fresh.start_recording()
    # Wait for Login screen to settle, then simulate physical tester touch at (540, 880) -> Sign In button
    AppDriver(fresh).id("login_submit_btn").assert_visible()
    fresh.simulate_virtual_tap(540, 880)

    spec_code, mappings_json = fresh.stop_and_generate_recording("login_smoke")
    assert "from oxium import expect" in spec_code
    assert "def test_login_smoke(app, net):" in spec_code
    assert 'app.id("login_submit_btn").tap()' in spec_code
    assert 'expect(net).to_have_called("POST", "/v1/auth/login")' in spec_code
    assert 'expect(app.id("dashboard_greeting")).to_be_visible()' in spec_code

    mappings = json.loads(mappings_json)
    assert len(mappings) == 1
    filename, stub = mappings[0]
    assert filename.endswith(".json")
    assert stub["request"]["method"] == "POST"
    assert stub["response"]["status"] == 200
    # Ensure Authorization header is never leaked into recorded stub headers
    lowered_headers = {k.lower() for k in stub["response"].get("headers", {})}
    assert "authorization" not in lowered_headers
    _ = (oxium_test_scope, app, net)


def test_flight_recorder_zero_io_on_pass_and_full_bundle_on_failure(
    tmp_path,
) -> None:
    """Verifies `on-failure` policy does zero disk writes on pass, and flushes PNG, ring-buffer frames,
    Perfetto trace, redacted HAR 1.2, UI hierarchy, JUnit XML, and offline HTML viewer on failure.
    """
    PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
    report_dir = tmp_path / "ci-reports"

    session = NativeSession.connect(target="virtual", report_dir=str(report_dir))
    drv = AppDriver(session)
    net_ctrl = NetworkController(session)
    net_ctrl.stub(
        "POST",
        "/v1/auth/login",
        status=200,
        json_body={"user": "CI Runner", "balance": "$900.00"},
    )

    # 1. Explicit live PNG screenshot API works anytime
    live_png = drv.screenshot()
    assert live_png[:8] == PNG_MAGIC

    # 2. Passing test -> ZERO disk artifacts written under `on-failure` policy!
    session.begin_test("tests/test_checkout.py::test_fast_passing_case")
    drv.id("email_input").type_text("pass@oxium.dev")
    rec_pass = json.loads(session.finish_test(True, None))
    assert rec_pass["passed"] is True
    assert rec_pass["artifacts"]["screenshot_path"] is None
    assert not (report_dir / "artifacts").exists()

    # 3. Failing test -> Flushes screenshot, ring-buffer frames, Perfetto trace, HAR 1.2, and hierarchy!
    session.reset_test_scope()
    net_ctrl.stub(
        "POST",
        "/v1/auth/login",
        status=200,
        json_body={"user": "CI Runner", "balance": "$900.00"},
    )
    session.begin_test("tests/test_checkout.py::test_flaky_checkout_failure")
    drv.id("email_input").type_text("fail@oxium.dev")
    drv.id("login_submit_btn").tap()

    rec_fail = json.loads(
        session.finish_test(
            False, "AssertionError: Expected element id='missing_promo_modal' to be visible"
        )
    )
    arts = rec_fail["artifacts"]

    # Verify PNG failure screenshot
    shot_bytes = open(arts["screenshot_path"], "rb").read()
    assert shot_bytes[:8] == PNG_MAGIC

    # Verify in-RAM ring-buffer frames were flushed to disk
    assert arts["recording_frame_count"] >= 2

    # Verify Google Perfetto traceEvents JSON (`ui.action` + `net.mitm` tracks)
    perfetto = json.loads(open(arts["perfetto_trace_path"], encoding="utf-8").read())
    cats = {ev.get("cat") for ev in perfetto["traceEvents"]}
    assert "ui.action" in cats
    assert "net.mitm" in cats

    # Verify HAR 1.2 archive + automatic Authorization header redaction
    har = json.loads(open(arts["har_path"], encoding="utf-8").read())
    assert har["log"]["version"] == "1.2"
    req_headers = {
        h["name"].lower(): h["value"]
        for h in har["log"]["entries"][0]["request"]["headers"]
    }
    assert req_headers["authorization"] == "[REDACTED]"

    # Verify ASCII + binary UI hierarchy dumps
    hier_txt = open(arts["hierarchy_txt_path"], encoding="utf-8").read()
    assert "dashboard_greeting" in hier_txt

    # Verify suite-level reports (`index.html`, `junit.xml`, `summary.json`)
    written = session.flush_suite_reports()
    assert any(p.endswith("index.html") for p in written)
    assert any(p.endswith("junit.xml") for p in written)
    assert any(p.endswith("summary.json") for p in written)

    junit_xml = (report_dir / "junit.xml").read_text(encoding="utf-8")
    assert 'tests="2" failures="1"' in junit_xml
    assert "[[ATTACHMENT|" in junit_xml

    html_doc = (report_dir / "index.html").read_text(encoding="utf-8")
    assert "Oxium Flight &amp; Trace Report" in html_doc
    assert "data:image/png;base64," in html_doc


def test_oxium_mcp_stdio_subprocess_agentic_spec_writing(tmp_path) -> None:
    """Spawns the real `oxium mcp` binary over stdio, drives an AI agent exploration loop,
    writes a verified pytest spec + WireMock JSON stubs, and verifies the generated file!
    """
    import subprocess
    from pathlib import Path

    oxium_bin = Path(__file__).resolve().parents[1] / "target" / "debug" / "oxium"
    assert oxium_bin.exists(), f"Expected compiled CLI binary at {oxium_bin}"

    proc = subprocess.Popen(
        [str(oxium_bin), "mcp"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None

    def mcp_call(req_id: int, method: str, params: dict | None = None) -> dict:
        msg = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = params
        proc.stdin.write(json.dumps(msg) + "\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        assert line, "MCP server closed stdout unexpectedly"
        return json.loads(line)

    try:
        init = mcp_call(1, "initialize", {})
        assert init["result"]["serverInfo"]["name"] == "oxium-mcp"

        # Agent inspects UI arena -> gets compact semantic elements + recommended selectors
        ui_res = mcp_call(
            2, "tools/call", {"name": "oxium_inspect_ui", "arguments": {}}
        )
        digest = json.loads(ui_res["result"]["content"][0]["text"])
        selectors = [el["recommended_selector"] for el in digest["semantic_elements"]]
        assert 'app.id("email_input")' in selectors
        assert 'app.id("login_submit_btn")' in selectors

        # Agent stubs login + stateful payment retry (503 -> 200) via MCP
        mcp_call(
            3,
            "tools/call",
            {
                "name": "oxium_network_stub",
                "arguments": {
                    "method": "POST",
                    "url_path": "/v1/auth/login",
                    "status": 200,
                    "json_body": {"user": "MCP Agent", "balance": "$12,340.00"},
                },
            },
        )

        # Agent executes verified UI actions
        mcp_call(
            4,
            "tools/call",
            {
                "name": "oxium_act",
                "arguments": {
                    "by": "test_id",
                    "value": "email_input",
                    "action": "type_text",
                    "text": "mcp-agent@oxium.dev",
                },
            },
        )
        tap_res = mcp_call(
            5,
            "tools/call",
            {
                "name": "oxium_act",
                "arguments": {
                    "by": "test_id",
                    "value": "login_submit_btn",
                    "action": "tap",
                },
            },
        )
        assert tap_res["result"]["isError"] is False

        # Agent inspects intercepted MITM traffic to confirm redacted headers & 200 payload
        net_res = mcp_call(
            6, "tools/call", {"name": "oxium_network_inspect", "arguments": {}}
        )
        net_data = json.loads(net_res["result"]["content"][0]["text"])
        assert net_data["exchange_count"] == 1
        assert (
            net_data["exchanges"][0]["request_headers"]["authorization"]
            == "[REDACTED]"
        )

        # Agent writes verified pytest spec + WireMock mappings to disk
        spec_out = tmp_path / "test_agent_generated.py"
        mocks_out = tmp_path / "mocks"
        gen_res = mcp_call(
            7,
            "tools/call",
            {
                "name": "oxium_generate_spec",
                "arguments": {
                    "test_name": "agent_generated_login",
                    "write_spec_path": str(spec_out),
                    "write_mocks_dir": str(mocks_out),
                },
            },
        )
        gen_data = json.loads(gen_res["result"]["content"][0]["text"])
        assert gen_data["correlated_steps"] == 2
        assert spec_out.exists()
        assert len(list((mocks_out / "mappings").glob("*.json"))) == 1
    finally:
        proc.stdin.close()
        proc.wait(timeout=5)


def test_app_lifecycle_expo_deep_links_lazy_scroll_and_passthrough_hosts() -> None:
    """Verifies app lifecycle (`clear_state`, `open_deep_link` with Expo URI scheme, `press_back`),
    `scroll_until_visible` on virtualized lists, and `add_passthrough_host`.
    """
    session = NativeSession.connect(target="virtual")
    app = AppDriver(session)
    net = NetworkController(session)

    net.add_passthrough_host("*.googleapis.com")
    app.open_deep_link("exp://127.0.0.1:8081/--/dashboard?user=ExpoEngineer")
    expect(app.id("dashboard_greeting")).to_have_text("Hello, ExpoEngineer")

    # Virtualized list item #9 is off-screen until scrolled into view
    scrolled = app.id("recent_tx_9").scroll_until_visible(max_swipes=5, dy=-500)
    assert scrolled["ok"] is True
    expect(app.id("recent_tx_9")).to_have_text("Invoice #904")

    # Back navigation returns cleanly to Login screen
    app.press_back()
    expect(app.id("login_submit_btn")).to_be_visible()

    # Jump via custom scheme and reset state back to cold-launch Login
    app.open_deep_link("oxium://dashboard?user=DirectScheme")
    expect(app.id("dashboard_greeting")).to_have_text("Hello, DirectScheme")
    app.clear_state()
    expect(app.id("login_submit_btn")).to_be_visible()


def test_network_modes_passthrough_hybrid_and_hermetic_with_live_upstream() -> None:
    """Verifies all three network modes (non-netmocked passthrough, hybrid, and strict hermetic)
    against a local live HTTP upstream server.
    """
    import http.server
    import threading

    class LiveUpstreamHandler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            payload = json.dumps({"live": True, "path": self.path}).encode("utf-8")
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, format: str, *args: object) -> None:
            return

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), LiveUpstreamHandler)
    port = server.server_address[1]
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    try:
        session = NativeSession.connect(target="virtual")
        net = NetworkController(session)
        opener = urllib.request.build_opener(
            urllib.request.ProxyHandler({"http": net.proxy_url})
        )

        # 1. Passthrough (non-netmocked): forwards live traffic untouched
        net.set_mode("passthrough")
        with opener.open(f"http://127.0.0.1:{port}/v1/live-passthrough", timeout=3) as resp:
            assert resp.status == 200
            assert json.loads(resp.read().decode("utf-8")) == {
                "live": True,
                "path": "/v1/live-passthrough",
            }

        # 2. Hybrid: mocked route returns WireMock stub, unmocked falls through to live upstream
        net.set_mode("hybrid")
        profile_stub = net.stub(
            "GET",
            "/v1/profile",
            status=200,
            json_body={"mocked": True, "user": "HybridPy"},
        )
        with opener.open(f"http://127.0.0.1:{port}/v1/profile", timeout=3) as resp:
            assert resp.status == 200
            assert json.loads(resp.read().decode("utf-8")) == {
                "mocked": True,
                "user": "HybridPy",
            }
        with opener.open(f"http://127.0.0.1:{port}/v1/live-fallback", timeout=3) as resp:
            assert resp.status == 200
            assert json.loads(resp.read().decode("utf-8"))["live"] is True
        expect(profile_stub).to_have_been_called(times=1)

        # 3. Hermetic (strict netmocked): mocked route succeeds, unmocked blocked with HTTP 599
        net.set_mode("hermetic")
        with opener.open(f"http://127.0.0.1:{port}/v1/profile", timeout=3) as resp:
            assert resp.status == 200
        expect(profile_stub).to_have_been_called(times=2)

        try:
            opener.open(f"http://127.0.0.1:{port}/v1/unmocked-leak", timeout=3)
            raise AssertionError("Expected HTTP 599 in hermetic mode")
        except urllib.error.HTTPError as exc:
            assert exc.code == 599
            payload = json.loads(exc.read().decode("utf-8"))
            assert payload["error"] == "oxium_hermetic_unmocked_request"
            assert payload["suggested_wiremock_stub"]["request"]["url"] == "/v1/unmocked-leak"
    finally:
        server.shutdown()
        server.server_close()


def test_mcp_stub_override_stateful_retry_codegen_and_hermetic_replay(tmp_path) -> None:
    """Verifies MCP stub overrides (401 -> 200), `list_item` role counts, `press_back`,
    stateful retry (`503 -> 200`) WireMock `responseSequence` codegen, and hermetic replay via `oxium run`.
    """
    import os
    import subprocess
    from pathlib import Path

    repo_root = Path(__file__).resolve().parents[1]
    oxium_bin = repo_root / "target" / "debug" / "oxium"
    assert oxium_bin.exists(), f"Expected compiled CLI binary at {oxium_bin}"

    proc = subprocess.Popen(
        [str(oxium_bin), "mcp"],
        cwd=str(repo_root),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    assert proc.stdin is not None and proc.stdout is not None

    def mcp_call(req_id: int, method: str, params: dict | None = None) -> dict:
        msg: dict = {"jsonrpc": "2.0", "id": req_id, "method": method}
        if params is not None:
            msg["params"] = params
        proc.stdin.write(json.dumps(msg) + "\n")
        proc.stdin.flush()
        line = proc.stdout.readline()
        assert line, "MCP server closed stdout unexpectedly"
        return json.loads(line)

    try:
        mcp_call(1, "initialize", {})
        mcp_call(
            2,
            "tools/call",
            {
                "name": "oxium_session_connect",
                "arguments": {"target": "virtual", "network_mode": "hermetic"},
            },
        )
        # Register 401 first, then override dynamically with 200 OK
        mcp_call(
            3,
            "tools/call",
            {
                "name": "oxium_network_stub",
                "arguments": {
                    "method": "POST",
                    "url_path": "/v1/auth/login",
                    "status": 401,
                    "json_body": {"error": "denied"},
                },
            },
        )
        mcp_call(
            4,
            "tools/call",
            {
                "name": "oxium_network_stub",
                "arguments": {
                    "method": "POST",
                    "url_path": "/v1/auth/login",
                    "status": 200,
                    "json_body": {"user": "HermeticAgent", "balance": "$4,200.00"},
                },
            },
        )
        mcp_call(
            5,
            "tools/call",
            {
                "name": "oxium_network_stub",
                "arguments": {
                    "method": "POST",
                    "url_path": "/v2/payments",
                    "sequence": [
                        {"status": 503, "json_body": {"error": "retry"}},
                        {"status": 200, "json_body": {"message": "Payment confirmed"}},
                    ],
                },
            },
        )
        mcp_call(
            6,
            "tools/call",
            {
                "name": "oxium_act",
                "arguments": {
                    "by": "test_id",
                    "value": "email_input",
                    "action": "type_text",
                    "text": "hermetic@oxium.dev",
                },
            },
        )
        mcp_call(
            7,
            "tools/call",
            {
                "name": "oxium_act",
                "arguments": {
                    "by": "test_id",
                    "value": "login_submit_btn",
                    "action": "tap",
                },
            },
        )
        role_check = mcp_call(
            8,
            "tools/call",
            {
                "name": "oxium_act",
                "arguments": {
                    "by": "role",
                    "value": "list_item",
                    "action": "expect_have_count",
                    "count": 3,
                },
            },
        )
        assert role_check["result"]["isError"] is False

        mcp_call(
            9,
            "tools/call",
            {
                "name": "oxium_act",
                "arguments": {
                    "by": "role",
                    "value": "button",
                    "role_text": "Pay Now",
                    "action": "tap",
                },
            },
        )
        mcp_call(
            10,
            "tools/call",
            {
                "name": "oxium_act",
                "arguments": {
                    "by": "text",
                    "value": "Payment confirmed",
                    "action": "expect_visible",
                },
            },
        )
        back_res = mcp_call(
            11,
            "tools/call",
            {"name": "oxium_act", "arguments": {"action": "press_back"}},
        )
        assert back_res["result"]["isError"] is False

        spec_out = tmp_path / "test_hermetic_retry.py"
        mocks_out = tmp_path / "mocks"
        gen_res = mcp_call(
            12,
            "tools/call",
            {
                "name": "oxium_generate_spec",
                "arguments": {
                    "test_name": "hermetic_retry",
                    "write_spec_path": str(spec_out),
                    "write_mocks_dir": str(mocks_out),
                },
            },
        )
        gen_data = json.loads(gen_res["result"]["content"][0]["text"])
        assert gen_data["wiremock_stub_count"] == 2
        assert "pytest_spec_code" not in gen_data
        spec_code = spec_out.read_text(encoding="utf-8")
        assert 'expect(net).to_have_called("POST", "/v2/payments", times=2)' in spec_code

        cfg_toml = tmp_path / "oxium.toml"
        cfg_toml.write_text(
            f'[project]\nname = "hermetic-ci"\n[network]\nmode = "hermetic"\nwiremock_dirs = ["mocks"]\n[reporting]\noutput_dir = "{(tmp_path / "reports").as_posix()}"\n',
            encoding="utf-8",
        )
        replay = subprocess.run(
            [str(oxium_bin), "--config", str(cfg_toml), "run", "-v", str(spec_out)],
            cwd=str(repo_root),
            env={**os.environ, "OXIUM_TARGET": "virtual"},
            capture_output=True,
            text=True,
            check=False,
        )
        assert replay.returncode == 0, f"Hermetic replay failed:\n{replay.stdout}\n{replay.stderr}"
    finally:
        proc.stdin.close()
        proc.wait(timeout=5)




