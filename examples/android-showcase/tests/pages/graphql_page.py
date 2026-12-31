"""Page Object for the GraphQL tab."""

from __future__ import annotations

from .base_page import BasePage


class GraphQlPage(BasePage):
    def open(self) -> GraphQlPage:
        self.go_to_graphql()
        return self

    def select_country_chip(self, code: str) -> GraphQlPage:
        self.app.id(f"gql_chip_{code.lower()}").tap()
        return self

    def enter_country_code(self, code: str) -> GraphQlPage:
        self.app.id("gql_country_code_input").type_text(code)
        return self

    def run_query(self) -> GraphQlPage:
        self.app.id("gql_query_btn").tap()
        self.refresh()
        return self

    def run_bookmark_mutation(self) -> GraphQlPage:
        self.app.id("gql_mutation_btn").tap()
        self.refresh()
        return self

    def open_raw_inspector(self) -> GraphQlPage:
        self.app.id("gql_open_detail_btn").tap()
        self.refresh()
        return self

    def back_from_inspector(self) -> GraphQlPage:
        self.app.id("gql_detail_back_btn").tap()
        self.refresh()
        return self

    @property
    def status_label(self):
        return self.app.id("gql_status_label")

    @property
    def country_name(self):
        return self.app.id("gql_country_name")

    @property
    def country_capital(self):
        return self.app.id("gql_country_capital")

    @property
    def country_currency(self):
        return self.app.id("gql_country_currency")

    @property
    def bookmark_status(self):
        return self.app.id("gql_bookmark_status")

    @property
    def detail_view(self):
        return self.app.id("gql_detail_view")

    @property
    def detail_query(self):
        return self.app.id("gql_detail_query")

    @property
    def detail_response(self):
        return self.app.id("gql_detail_response")
