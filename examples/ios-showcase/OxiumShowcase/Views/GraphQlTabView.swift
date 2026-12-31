import SwiftUI

private let getCountryQuery =
    "query GetCountry($code: ID!) { country(code: $code) { code name capital currency emoji } }"

private let bookmarkCountryMutation =
    "mutation BookmarkCountry($code: ID!) { bookmarkCountry(code: $code) { code bookmarked } }"

struct GraphQlTabView: View {
    let client: ShowcaseClient
    let resetToken: Int

    @State private var countryCode = "US"
    @State private var loading = false
    @State private var statusLabel = "IDLE"
    @State private var country: CountryResult?
    @State private var lastQuery = getCountryQuery
    @State private var lastResponse = ""
    @State private var bookmarkResult = "none"
    @State private var showDetail = false

    var body: some View {
        Group {
            if showDetail {
                detailView
            } else {
                mainView
            }
        }
        .onChange(of: resetToken) { _ in
            countryCode = "US"
            loading = false
            statusLabel = "IDLE"
            country = nil
            lastQuery = getCountryQuery
            lastResponse = ""
            bookmarkResult = "none"
            showDetail = false
        }
    }

    private var detailView: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Button("Back to GraphQL") { showDetail = false }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("gql_detail_back_btn")

                Text("Last GraphQL Document").font(.headline)
                Text(lastQuery)
                    .font(.caption.monospaced())
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(.secondarySystemBackground))
                    .clipShape(RoundedRectangle(cornerRadius: 8))
                    .accessibilityIdentifier("gql_detail_query")

                Text("Last Raw Response").font(.headline)
                Text(lastResponse.isEmpty ? "(empty)" : lastResponse)
                    .font(.caption.monospaced())
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(.secondarySystemBackground))
                    .clipShape(RoundedRectangle(cornerRadius: 8))
                    .accessibilityIdentifier("gql_detail_response")
            }
            .padding()
        }
        .accessibilityIdentifier("gql_detail_view")
    }

    private var mainView: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text("GraphQL")
                    .font(.title2.bold())
                    .accessibilityIdentifier("gql_header")
                Text("Queries & mutations against countries.trevorblades.com/graphql.")
                    .font(.caption)
                    .foregroundStyle(.secondary)

                TextField("ISO Country Code", text: $countryCode)
                    .textFieldStyle(.roundedBorder)
                    .textInputAutocapitalization(.characters)
                    .autocorrectionDisabled()
                    .accessibilityIdentifier("gql_country_code_input")

                HStack(spacing: 8) {
                    ForEach(["US", "DE", "JP"], id: \.self) { code in
                        Button(code) { countryCode = code }
                            .font(.caption)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 6)
                            .background(countryCode == code ? Color.orange.opacity(0.25) : Color(.tertiarySystemBackground))
                            .clipShape(Capsule())
                            .accessibilityIdentifier("gql_chip_\(code.lowercased())")
                    }
                }

                HStack(spacing: 8) {
                    Button("Run Query") {
                        Task { await runQuery() }
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("gql_query_btn")

                    Button("Bookmark") {
                        Task { await runMutation() }
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("gql_mutation_btn")
                }

                if loading { ProgressView() }

                GroupBox {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(statusLabel)
                            .font(.caption.bold())
                            .foregroundStyle(.orange)
                            .accessibilityIdentifier("gql_status_label")

                        if let c = country {
                            Text(c.emoji)
                                .font(.largeTitle)
                                .accessibilityIdentifier("gql_country_emoji")
                            Text(c.name)
                                .font(.title3.bold())
                                .accessibilityIdentifier("gql_country_name")
                            Text("Capital: \(c.capital)")
                                .accessibilityIdentifier("gql_country_capital")
                            Text("Currency: \(c.currency)")
                                .accessibilityIdentifier("gql_country_currency")
                        } else {
                            Text("No country loaded yet.")
                                .accessibilityIdentifier("gql_country_name")
                        }

                        Text("Bookmark: \(bookmarkResult)")
                            .font(.caption)
                            .accessibilityIdentifier("gql_bookmark_status")
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }

                Button("Inspect Raw GraphQL Payload") { showDetail = true }
                    .buttonStyle(.bordered)
                    .frame(maxWidth: .infinity)
                    .accessibilityIdentifier("gql_open_detail_btn")
            }
            .padding()
        }
    }

    private func runQuery() async {
        loading = true
        defer { loading = false }
        lastQuery = getCountryQuery
        let res = await client.postJson(
            url: ShowcaseEndpoints.graphqlUrl,
            payload: [
                "operationName": "GetCountry",
                "query": getCountryQuery,
                "variables": ["code": countryCode.uppercased()],
            ]
        )
        lastResponse = String(res.body.prefix(800))
        statusLabel = res.statusCode > 0 ? "HTTP \(res.statusCode)" : "NETWORK_ERROR"
        country = (200...299).contains(res.statusCode) ? parseCountry(res.body) : nil
    }

    private func runMutation() async {
        loading = true
        defer { loading = false }
        lastQuery = bookmarkCountryMutation
        let res = await client.postJson(
            url: ShowcaseEndpoints.graphqlUrl,
            payload: [
                "operationName": "BookmarkCountry",
                "query": bookmarkCountryMutation,
                "variables": ["code": countryCode.uppercased()],
            ]
        )
        lastResponse = String(res.body.prefix(800))
        statusLabel = res.statusCode > 0 ? "HTTP \(res.statusCode)" : "NETWORK_ERROR"
        if let root = try? JSONSerialization.jsonObject(with: Data(res.body.utf8)) as? [String: Any],
           let data = root["data"] as? [String: Any],
           let bm = data["bookmarkCountry"] as? [String: Any],
           (bm["bookmarked"] as? Bool) == true {
            bookmarkResult = "Bookmarked \(bm["code"] as? String ?? countryCode)"
        } else {
            bookmarkResult = "Mutation HTTP \(res.statusCode)"
        }
    }

    private func parseCountry(_ rawJson: String) -> CountryResult? {
        guard let root = try? JSONSerialization.jsonObject(with: Data(rawJson.utf8)) as? [String: Any],
              let data = root["data"] as? [String: Any],
              let node = data["country"] as? [String: Any] else {
            return nil
        }
        return CountryResult(
            code: node["code"] as? String ?? "",
            name: node["name"] as? String ?? "Unknown",
            capital: node["capital"] as? String ?? "N/A",
            currency: node["currency"] as? String ?? "N/A",
            emoji: node["emoji"] as? String ?? ""
        )
    }
}
