"""NetMock (REST HTTPS) POM tests: static stubs, detail views, retries, hermetic 599, and offline mode."""

from __future__ import annotations

from oxium import NetworkController, expect

from pages import NetMockPage


def test_fetch_mocked_posts_and_open_detail_view(
    netmock_page: NetMockPage,
    net: NetworkController,
) -> None:
    netmock_page.open().fetch_posts()

    expect(netmock_page.http_status).to_have_text("HTTP 200")
    expect(netmock_page.status_banner).to_have_text("Loaded 5 posts")
    expect(net).to_have_called("GET", "/posts", times=1, status=200)
    expect(net).to_have_no_unmocked_requests()

    # Tap the first mocked post card and assert its detail screen
    netmock_page.open_post_detail(0)
    expect(netmock_page.detail_view).to_be_visible()
    expect(netmock_page.detail_id).to_have_text("Post #101")
    expect(netmock_page.detail_title).to_have_text("Oxium Deterministic Feed")
    expect(netmock_page.detail_body).to_contain_text("hermetic CI mode")

    netmock_page.back_from_detail()
    expect(netmock_page.status_banner).to_have_text("Loaded 5 posts")


def test_post_create_matches_jsonpath_stub(
    netmock_page: NetMockPage,
    net: NetworkController,
) -> None:
    netmock_page.open().create_post("Oxium Showcase Post")

    expect(netmock_page.http_status).to_have_text("HTTP 201")
    expect(netmock_page.status_banner).to_contain_text("9001")
    expect(net).to_have_called("POST", "/posts", times=1, status=201)
    expect(net).to_have_no_unmocked_requests()


def test_stateful_retry_sequence_503_to_200(
    netmock_page: NetMockPage,
    net: NetworkController,
) -> None:
    retry_stub = (
        net.sequence("GET", "/posts/1", host="jsonplaceholder.typicode.com")
        .then_respond(503, json_body={"error": "upstream_unavailable"})
        .then_respond(503, json_body={"error": "upstream_still_warming"})
        .then_respond(200, json_body={"id": 1, "title": "Recovered After Retries"})
        .register()
    )

    netmock_page.open().trigger_retry_call()

    netmock_page.wait_for_text("rest_http_status_label", "HTTP 200")
    expect(netmock_page.retry_count).to_have_text("Attempts: 3")
    expect(netmock_page.status_banner).to_contain_text("Recovered After Retries")
    expect(retry_stub).to_have_been_called(times=3)
    expect(net).to_have_no_unmocked_requests()


def test_hermetic_mode_blocks_unmocked_httpbin_with_599(
    netmock_page: NetMockPage,
    net: NetworkController,
) -> None:
    net.set_mode("hermetic")
    netmock_page.open().call_unmocked_httpbin()

    netmock_page.wait_for_text("rest_http_status_label", "HTTP 599")
    expect(netmock_page.status_banner).to_contain_text("Blocked by Oxium Hermetic")


def test_offline_network_condition_and_recovery(
    netmock_page: NetMockPage,
    net: NetworkController,
) -> None:
    netmock_page.open()

    net.set_conditions(offline=True)
    try:
        netmock_page.check_user()
        # Oxium's MITM proxy synthesizes HTTP 503 when offline condition is active.
        netmock_page.wait_for_text("rest_http_status_label", "HTTP 503")
    finally:
        net.clear_conditions()

    netmock_page.check_user()
    netmock_page.wait_for_text("rest_http_status_label", "HTTP 200")
    expect(netmock_page.status_banner).to_contain_text("Ada Lovelace")
