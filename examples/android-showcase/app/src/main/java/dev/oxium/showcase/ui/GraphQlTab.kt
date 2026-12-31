package dev.oxium.showcase.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.oxium.showcase.model.CountryResult
import dev.oxium.showcase.net.ShowcaseClient
import dev.oxium.showcase.net.ShowcaseEndpoints
import kotlinx.coroutines.launch
import org.json.JSONObject

private const val GET_COUNTRY_QUERY =
    """query GetCountry(${'$'}code: ID!) { country(code: ${'$'}code) { code name capital currency emoji } }"""

private const val BOOKMARK_COUNTRY_MUTATION =
    """mutation BookmarkCountry(${'$'}code: ID!) { bookmarkCountry(code: ${'$'}code) { code bookmarked } }"""

@Composable
fun GraphQlTab(
    client: ShowcaseClient,
    resetToken: Int,
) {
    val scope = rememberCoroutineScope()
    var countryCode by remember(resetToken) { mutableStateOf("US") }
    var loading by remember(resetToken) { mutableStateOf(false) }
    var statusLabel by remember(resetToken) { mutableStateOf("IDLE") }
    var country by remember(resetToken) { mutableStateOf<CountryResult?>(null) }
    var lastQuery by remember(resetToken) { mutableStateOf(GET_COUNTRY_QUERY) }
    var lastResponse by remember(resetToken) { mutableStateOf("") }
    var bookmarkResult by remember(resetToken) { mutableStateOf("none") }
    var showDetail by remember(resetToken) { mutableStateOf(false) }

    if (showDetail) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(16.dp)
                .verticalScroll(rememberScrollState())
                .testTag("gql_detail_view"),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedButton(
                onClick = { showDetail = false },
                modifier = Modifier.testTag("gql_detail_back_btn"),
            ) {
                Text("Back to GraphQL")
            }
            Text("Last GraphQL Document", style = MaterialTheme.typography.titleMedium)
            Card(modifier = Modifier.fillMaxWidth()) {
                Text(
                    text = lastQuery,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier
                        .padding(12.dp)
                        .testTag("gql_detail_query"),
                )
            }
            Text("Last Raw Response", style = MaterialTheme.typography.titleMedium)
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
            ) {
                Text(
                    text = lastResponse.ifBlank { "(empty)" },
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier
                        .padding(12.dp)
                        .testTag("gql_detail_response"),
                )
            }
        }
        return
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Spacer(modifier = Modifier.height(4.dp))
        Text(
            text = "GraphQL",
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
            modifier = Modifier.testTag("gql_header"),
        )
        Text(
            text = "Queries & mutations against countries.trevorblades.com/graphql.",
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )

        OutlinedTextField(
            value = countryCode,
            onValueChange = { countryCode = it.uppercase().take(2) },
            label = { Text("ISO Country Code") },
            singleLine = true,
            modifier = Modifier
                .fillMaxWidth()
                .testTag("gql_country_code_input"),
        )

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf("US", "DE", "JP").forEach { code ->
                FilterChip(
                    selected = countryCode == code,
                    onClick = { countryCode = code },
                    label = { Text(code) },
                    modifier = Modifier.testTag("gql_chip_${code.lowercase()}"),
                )
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Button(
                onClick = {
                    scope.launch {
                        loading = true
                        lastQuery = GET_COUNTRY_QUERY
                        val body = JSONObject()
                            .put("operationName", "GetCountry")
                            .put("query", GET_COUNTRY_QUERY)
                            .put("variables", JSONObject().put("code", countryCode))
                        val res = client.postJson(ShowcaseEndpoints.GRAPHQL_URL, body)
                        loading = false
                        lastResponse = res.body.take(800)
                        statusLabel = if (res.statusCode > 0) "HTTP ${res.statusCode}" else "NETWORK_ERROR"
                        country = if (res.statusCode in 200..299) {
                            parseCountry(res.body)
                        } else {
                            null
                        }
                    }
                },
                modifier = Modifier
                    .weight(1f)
                    .testTag("gql_query_btn"),
            ) {
                Text("Run Query")
            }

            OutlinedButton(
                onClick = {
                    scope.launch {
                        loading = true
                        lastQuery = BOOKMARK_COUNTRY_MUTATION
                        val body = JSONObject()
                            .put("operationName", "BookmarkCountry")
                            .put("query", BOOKMARK_COUNTRY_MUTATION)
                            .put("variables", JSONObject().put("code", countryCode))
                        val res = client.postJson(ShowcaseEndpoints.GRAPHQL_URL, body)
                        loading = false
                        lastResponse = res.body.take(800)
                        statusLabel = if (res.statusCode > 0) "HTTP ${res.statusCode}" else "NETWORK_ERROR"
                        bookmarkResult = runCatching {
                            val data = JSONObject(res.body)
                                .optJSONObject("data")
                                ?.optJSONObject("bookmarkCountry")
                            if (data != null && data.optBoolean("bookmarked", false)) {
                                "Bookmarked ${data.optString("code", countryCode)}"
                            } else {
                                "Mutation HTTP ${res.statusCode}"
                            }
                        }.getOrDefault("Mutation Error")
                    }
                },
                modifier = Modifier
                    .weight(1f)
                    .testTag("gql_mutation_btn"),
            ) {
                Text("Bookmark")
            }
        }

        if (loading) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }

        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
        ) {
            Column(
                modifier = Modifier.padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = statusLabel,
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                    modifier = Modifier.testTag("gql_status_label"),
                )
                val c = country
                if (c != null) {
                    Text(
                        text = c.emoji,
                        style = MaterialTheme.typography.headlineMedium,
                        modifier = Modifier.testTag("gql_country_emoji"),
                    )
                    Text(
                        text = c.name,
                        style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.Bold,
                        modifier = Modifier.testTag("gql_country_name"),
                    )
                    Text(
                        text = "Capital: ${c.capital}",
                        modifier = Modifier.testTag("gql_country_capital"),
                    )
                    Text(
                        text = "Currency: ${c.currency}",
                        modifier = Modifier.testTag("gql_country_currency"),
                    )
                } else {
                    Text(
                        text = "No country loaded yet.",
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.testTag("gql_country_name"),
                    )
                }
                Text(
                    text = "Bookmark: $bookmarkResult",
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.testTag("gql_bookmark_status"),
                )
            }
        }

        OutlinedButton(
            onClick = { showDetail = true },
            modifier = Modifier
                .fillMaxWidth()
                .testTag("gql_open_detail_btn"),
        ) {
            Text("Inspect Raw GraphQL Payload")
        }

        Spacer(modifier = Modifier.height(16.dp))
    }
}

private fun parseCountry(rawJson: String): CountryResult? {
    return runCatching {
        val node = JSONObject(rawJson)
            .optJSONObject("data")
            ?.optJSONObject("country")
            ?: return null
        CountryResult(
            code = node.optString("code", ""),
            name = node.optString("name", "Unknown"),
            capital = node.optString("capital", "N/A"),
            currency = node.optString("currency", "N/A"),
            emoji = node.optString("emoji", ""),
        )
    }.getOrNull()
}
