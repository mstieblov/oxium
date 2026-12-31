"""GraphQL POM tests verifying operationName/variable matching, mutations, and raw inspector."""

from __future__ import annotations

from oxium import NetworkController, expect

from pages import GraphQlPage


def test_graphql_query_matches_variables_for_us_and_jp(
    graphql_page: GraphQlPage,
    net: NetworkController,
) -> None:
    graphql_page.open().select_country_chip("US").run_query()
    graphql_page.wait_for_text("gql_status_label", "HTTP 200")
    expect(graphql_page.country_name).to_have_text("United States (Mocked)")
    expect(graphql_page.country_capital).to_contain_text("Washington D.C.")
    expect(graphql_page.country_currency).to_contain_text("USD")

    graphql_page.select_country_chip("JP").run_query()
    graphql_page.wait_for_text("gql_country_name", "Japan (Mocked)")
    expect(graphql_page.country_capital).to_contain_text("Tokyo")
    expect(graphql_page.country_currency).to_contain_text("JPY")

    expect(net).to_have_called("POST", "/graphql", times=2, status=200)
    expect(net).to_have_no_unmocked_requests()


def test_graphql_mutation_and_raw_inspector_detail_view(
    graphql_page: GraphQlPage,
    net: NetworkController,
) -> None:
    graphql_page.open().select_country_chip("JP").run_bookmark_mutation()
    expect(graphql_page.status_label).to_have_text("HTTP 200")
    expect(graphql_page.bookmark_status).to_have_text("Bookmark: Bookmarked JP")
    expect(net).to_have_called("POST", "/graphql", times=1, status=200)

    graphql_page.open_raw_inspector()
    expect(graphql_page.detail_view).to_be_visible()
    expect(graphql_page.detail_query).to_contain_text("mutation BookmarkCountry")
    expect(graphql_page.detail_response).to_contain_text("bookmarked")

    graphql_page.back_from_inspector()
    expect(graphql_page.bookmark_status).to_have_text("Bookmark: Bookmarked JP")
    expect(net).to_have_no_unmocked_requests()
