package dev.oxium.showcase.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.oxium.showcase.model.PostItem
import dev.oxium.showcase.net.ShowcaseClient
import dev.oxium.showcase.net.ShowcaseEndpoints
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

@Composable
fun NetMockTab(
    client: ShowcaseClient,
    deepLinkPostId: Int?,
    resetToken: Int,
) {
    val scope = rememberCoroutineScope()
    var loading by remember(resetToken) { mutableStateOf(false) }
    var httpStatus by remember(resetToken) { mutableStateOf("IDLE") }
    var latencyLabel by remember(resetToken) { mutableStateOf("0 ms") }
    var retryCount by remember(resetToken) { mutableIntStateOf(0) }
    var statusBanner by remember(resetToken) { mutableStateOf("Tap an action to fire HTTPS traffic.") }
    var rawBody by remember(resetToken) { mutableStateOf("") }
    var newPostTitle by remember(resetToken) { mutableStateOf("Oxium Demo Post") }
    var posts by remember(resetToken) { mutableStateOf<List<PostItem>>(emptyList()) }
    var selectedPost by remember(resetToken) { mutableStateOf<PostItem?>(null) }

    LaunchedEffect(deepLinkPostId, resetToken) {
        if (deepLinkPostId != null && selectedPost == null && posts.isEmpty()) {
            selectedPost = PostItem(
                id = deepLinkPostId,
                title = "Deep-linked Post #$deepLinkPostId",
                body = "Opened via oxium://showcase/netmock/$deepLinkPostId",
            )
        }
    }

    val currentDetail = selectedPost
    if (currentDetail != null) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(16.dp)
                .testTag("rest_detail_view"),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedButton(
                onClick = { selectedPost = null },
                modifier = Modifier.testTag("rest_detail_back_btn"),
            ) {
                Text("Back to NetMock")
            }
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Text(
                        text = "Post #${currentDetail.id}",
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.testTag("rest_detail_id"),
                    )
                    Text(
                        text = currentDetail.title,
                        style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.Bold,
                        modifier = Modifier.testTag("rest_detail_title"),
                    )
                    Text(
                        text = currentDetail.body,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.testTag("rest_detail_body"),
                    )
                }
            }
        }
        return
    }

    LazyColumn(
        modifier = Modifier
            .fillMaxSize()
            .padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item {
            Spacer(modifier = Modifier.height(4.dp))
            Text(
                text = "NetMock (REST HTTPS)",
                style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.testTag("netmock_header"),
            )
            Text(
                text = "Public JSONPlaceholder & httpbin endpoints for MITM interception.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }

        item {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (loading) {
                        LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = httpStatus,
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.Bold,
                            modifier = Modifier.testTag("rest_http_status_label"),
                        )
                        Text(
                            text = latencyLabel,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.testTag("rest_latency_label"),
                        )
                    }
                    Text(
                        text = "Attempts: $retryCount",
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.testTag("rest_retry_count_label"),
                    )
                    Text(
                        text = statusBanner,
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.testTag("rest_status_banner"),
                    )
                }
            }
        }

        item {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = {
                            scope.launch {
                                loading = true
                                val res = client.get("${ShowcaseEndpoints.REST_BASE}/posts?_limit=5")
                                loading = false
                                retryCount = res.attempts
                                latencyLabel = "${res.latencyMs} ms"
                                httpStatus = if (res.statusCode > 0) "HTTP ${res.statusCode}" else "NETWORK_ERROR"
                                rawBody = res.body.take(400)
                                if (res.statusCode in 200..299) {
                                    posts = parsePosts(res.body)
                                    statusBanner = "Loaded ${posts.size} posts"
                                } else {
                                    posts = emptyList()
                                    statusBanner = res.error ?: "Failed (${res.statusCode})"
                                }
                            }
                        },
                        modifier = Modifier
                            .weight(1f)
                            .testTag("rest_fetch_posts_btn"),
                    ) {
                        Text("Fetch Posts")
                    }

                    OutlinedButton(
                        onClick = {
                            scope.launch {
                                loading = true
                                val res = client.getWithRetry(
                                    "${ShowcaseEndpoints.REST_BASE}/posts/1",
                                    maxAttempts = 3,
                                    retryDelayMs = 150L,
                                )
                                loading = false
                                retryCount = res.attempts
                                latencyLabel = "${res.latencyMs} ms"
                                httpStatus = if (res.statusCode > 0) "HTTP ${res.statusCode}" else "NETWORK_ERROR"
                                rawBody = res.body.take(400)
                                statusBanner = if (res.statusCode in 200..299) {
                                    val title = runCatching { JSONObject(res.body).optString("title") }.getOrDefault("OK")
                                    "Retry OK ($retryCount attempts): $title"
                                } else {
                                    res.error ?: "Retry failed (${res.statusCode})"
                                }
                            }
                        },
                        modifier = Modifier
                            .weight(1f)
                            .testTag("rest_retry_btn"),
                    ) {
                        Text("Retry 503→200")
                    }
                }

                OutlinedTextField(
                    value = newPostTitle,
                    onValueChange = { newPostTitle = it },
                    label = { Text("New Post Title") },
                    singleLine = true,
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("rest_post_title_input"),
                )

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = {
                            scope.launch {
                                loading = true
                                val payload = JSONObject()
                                    .put("title", newPostTitle)
                                    .put("body", "Created by Oxium Showcase")
                                    .put("userId", 1)
                                val res = client.postJson(
                                    "${ShowcaseEndpoints.REST_BASE}/posts",
                                    payload,
                                    headers = mapOf("X-Oxium-Showcase" to "rest-post"),
                                )
                                loading = false
                                retryCount = res.attempts
                                latencyLabel = "${res.latencyMs} ms"
                                httpStatus = if (res.statusCode > 0) "HTTP ${res.statusCode}" else "NETWORK_ERROR"
                                rawBody = res.body.take(400)
                                statusBanner = if (res.statusCode in 200..299) {
                                    val id = runCatching { JSONObject(res.body).opt("id") }.getOrNull()
                                    "Created post id=$id"
                                } else {
                                    res.error ?: "Create failed (${res.statusCode})"
                                }
                            }
                        },
                        modifier = Modifier
                            .weight(1f)
                            .testTag("rest_create_post_btn"),
                    ) {
                        Text("POST Create")
                    }

                    OutlinedButton(
                        onClick = {
                            scope.launch {
                                loading = true
                                val res = client.get(ShowcaseEndpoints.HTTPBIN_GET)
                                loading = false
                                retryCount = res.attempts
                                latencyLabel = "${res.latencyMs} ms"
                                httpStatus = if (res.statusCode > 0) "HTTP ${res.statusCode}" else "NETWORK_ERROR"
                                rawBody = res.body.take(400)
                                statusBanner = when (res.statusCode) {
                                    599 -> "Blocked by Oxium Hermetic (599)"
                                    in 200..299 -> "httpbin responded OK"
                                    else -> res.error ?: "Unmocked call (${res.statusCode})"
                                }
                            }
                        },
                        modifier = Modifier
                            .weight(1f)
                            .testTag("rest_unmocked_btn"),
                    ) {
                        Text("Call httpbin")
                    }
                }

                OutlinedButton(
                    onClick = {
                        scope.launch {
                            loading = true
                            val res = client.get("${ShowcaseEndpoints.REST_BASE}/users/1")
                            loading = false
                            retryCount = res.attempts
                            latencyLabel = "${res.latencyMs} ms"
                            httpStatus = if (res.statusCode > 0) "HTTP ${res.statusCode}" else "NETWORK_ERROR"
                            rawBody = res.body.take(400)
                            statusBanner = if (res.statusCode in 200..299) {
                                val name = runCatching { JSONObject(res.body).optString("name") }.getOrDefault("User")
                                "User loaded: $name"
                            } else {
                                res.error ?: "Offline/Error (${res.statusCode})"
                            }
                        }
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("rest_offline_check_btn"),
                ) {
                    Text("Check User (Offline / 3G)")
                }
            }
        }

        if (rawBody.isNotBlank()) {
            item {
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
                ) {
                    Text(
                        text = rawBody,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier
                            .padding(10.dp)
                            .testTag("rest_response_body"),
                    )
                }
            }
        }

        itemsIndexed(posts) { index, post ->
            Card(
                modifier = Modifier
                    .fillMaxWidth()
                    .testTag("rest_post_item_$index")
                    .clickable { selectedPost = post },
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            ) {
                Column(modifier = Modifier.padding(12.dp)) {
                    Text(
                        text = "#${post.id} ${post.title}",
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                    )
                    Text(
                        text = post.body,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                    )
                }
            }
        }

        item { Spacer(modifier = Modifier.height(16.dp)) }
    }
}

private fun parsePosts(rawJson: String): List<PostItem> {
    return runCatching {
        val arr = JSONArray(rawJson)
        buildList {
            for (i in 0 until arr.length()) {
                val obj = arr.getJSONObject(i)
                add(
                    PostItem(
                        id = obj.optInt("id", i + 1),
                        title = obj.optString("title", "Untitled"),
                        body = obj.optString("body", ""),
                        userId = obj.optInt("userId", 1),
                    ),
                )
            }
        }
    }.getOrDefault(emptyList())
}
