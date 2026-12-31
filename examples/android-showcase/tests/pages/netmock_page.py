"""Page Object for the NetMock (REST HTTPS) tab."""

from __future__ import annotations

from .base_page import BasePage


class NetMockPage(BasePage):
    def open(self) -> NetMockPage:
        self.go_to_netmock()
        return self

    def fetch_posts(self) -> NetMockPage:
        self.app.id("rest_fetch_posts_btn").tap()
        self.refresh()
        return self

    def open_post_detail(self, index: int = 0) -> NetMockPage:
        self.scroll_to(f"rest_post_item_{index}", max_swipes=4, dy=-600)
        self.app.id(f"rest_post_item_{index}").tap()
        self.refresh()
        return self

    def back_from_detail(self) -> NetMockPage:
        self.app.id("rest_detail_back_btn").tap()
        self.refresh()
        return self

    def create_post(self, title: str) -> NetMockPage:
        self.app.id("rest_post_title_input").type_text(title)
        self.app.id("rest_create_post_btn").tap()
        self.refresh()
        return self

    def trigger_retry_call(self) -> NetMockPage:
        self.app.id("rest_retry_btn").tap()
        self.refresh()
        return self

    def call_unmocked_httpbin(self) -> NetMockPage:
        self.app.id("rest_unmocked_btn").tap()
        self.refresh()
        return self

    def check_user(self) -> NetMockPage:
        self.app.id("rest_offline_check_btn").tap()
        self.refresh()
        return self

    @property
    def http_status(self):
        return self.app.id("rest_http_status_label")

    @property
    def status_banner(self):
        return self.app.id("rest_status_banner")

    @property
    def retry_count(self):
        return self.app.id("rest_retry_count_label")

    @property
    def detail_view(self):
        return self.app.id("rest_detail_view")

    @property
    def detail_id(self):
        return self.app.id("rest_detail_id")

    @property
    def detail_title(self):
        return self.app.id("rest_detail_title")

    @property
    def detail_body(self):
        return self.app.id("rest_detail_body")
