import SwiftUI

struct NetMockTabView: View {
    let client: ShowcaseClient
    let deepLinkPostId: Int?
    let resetToken: Int

    @State private var loading = false
    @State private var httpStatus = "IDLE"
    @State private var latencyLabel = "0 ms"
    @State private var retryCount = 0
    @State private var statusBanner = "Tap an action to fire HTTPS traffic."
    @State private var rawBody = ""
    @State private var newPostTitle = "Oxium Demo Post"
    @State private var posts: [PostItem] = []
    @State private var selectedPost: PostItem?

    var body: some View {
        Group {
            if let detail = selectedPost {
                detailView(detail)
            } else {
                listView
            }
        }
        .onChange(of: deepLinkPostId) { newId in
            if let postId = newId {
                selectedPost = PostItem(
                    id: postId,
                    title: "Deep-linked Post #\(postId)",
                    body: "Opened via oxium://showcase/netmock/\(postId)"
                )
            }
        }
        .onAppear {
            if let postId = deepLinkPostId, selectedPost == nil && posts.isEmpty {
                selectedPost = PostItem(
                    id: postId,
                    title: "Deep-linked Post #\(postId)",
                    body: "Opened via oxium://showcase/netmock/\(postId)"
                )
            }
        }
        .onChange(of: resetToken) { _ in
            loading = false
            httpStatus = "IDLE"
            latencyLabel = "0 ms"
            retryCount = 0
            statusBanner = "Tap an action to fire HTTPS traffic."
            rawBody = ""
            newPostTitle = "Oxium Demo Post"
            posts = []
            selectedPost = nil
        }
    }

    private func detailView(_ detail: PostItem) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Button("Back to NetMock") { selectedPost = nil }
                .buttonStyle(.bordered)
                .accessibilityIdentifier("rest_detail_back_btn")

            GroupBox {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Post #\(detail.id)")
                        .font(.caption.bold())
                        .foregroundStyle(.orange)
                        .accessibilityIdentifier("rest_detail_id")
                    Text(detail.title)
                        .font(.title3.bold())
                        .accessibilityIdentifier("rest_detail_title")
                    Text(detail.body)
                        .font(.body)
                        .accessibilityIdentifier("rest_detail_body")
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            Spacer()
        }
        .padding()
        .accessibilityIdentifier("rest_detail_view")
    }

    private var listView: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text("NetMock (REST HTTPS)")
                    .font(.title2.bold())
                    .accessibilityIdentifier("netmock_header")
                Text("Public JSONPlaceholder & httpbin endpoints for MITM interception.")
                    .font(.caption)
                    .foregroundStyle(.secondary)

                GroupBox {
                    VStack(alignment: .leading, spacing: 6) {
                        if loading { ProgressView() }
                        HStack {
                            Text(httpStatus)
                                .font(.headline)
                                .accessibilityIdentifier("rest_http_status_label")
                            Spacer()
                            Text(latencyLabel)
                                .font(.caption)
                                .accessibilityIdentifier("rest_latency_label")
                        }
                        Text("Attempts: \(retryCount)")
                            .font(.caption)
                            .accessibilityIdentifier("rest_retry_count_label")
                        Text(statusBanner)
                            .font(.subheadline)
                            .accessibilityIdentifier("rest_status_banner")
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }

                HStack(spacing: 8) {
                    Button("Fetch Posts") {
                        Task { await fetchPosts() }
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("rest_fetch_posts_btn")

                    Button("Retry 503→200") {
                        Task { await retryCall() }
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("rest_retry_btn")
                }

                TextField("New Post Title", text: $newPostTitle)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("rest_post_title_input")

                HStack(spacing: 8) {
                    Button("POST Create") {
                        Task { await createPost() }
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("rest_create_post_btn")

                    Button("Call httpbin") {
                        Task { await callHttpbin() }
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("rest_unmocked_btn")
                }

                Button("Check User (Offline / 3G)") {
                    Task { await checkUser() }
                }
                .buttonStyle(.bordered)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("rest_offline_check_btn")

                if !rawBody.isEmpty {
                    Text(rawBody)
                        .font(.caption.monospaced())
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color(.secondarySystemBackground))
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                        .accessibilityIdentifier("rest_response_body")
                }

                ForEach(Array(posts.enumerated()), id: \.offset) { index, post in
                    Button {
                        selectedPost = post
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("#\(post.id) \(post.title)")
                                .fontWeight(.semibold)
                                .lineLimit(1)
                            Text(post.body)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(10)
                        .background(Color(.secondarySystemBackground))
                        .clipShape(RoundedRectangle(cornerRadius: 8))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("rest_post_item_\(index)")
                }
            }
            .padding()
        }
    }

    private func fetchPosts() async {
        loading = true
        defer { loading = false }
        let res = await client.get(url: "\(ShowcaseEndpoints.restBase)/posts?_limit=5")
        retryCount = res.attempts
        latencyLabel = "\(res.latencyMs) ms"
        httpStatus = res.statusCode > 0 ? "HTTP \(res.statusCode)" : "NETWORK_ERROR"
        rawBody = String(res.body.prefix(400))
        if (200...299).contains(res.statusCode) {
            posts = parsePosts(res.body)
            statusBanner = "Loaded \(posts.count) posts"
        } else {
            posts = []
            statusBanner = res.error ?? "Failed (\(res.statusCode))"
        }
    }

    private func retryCall() async {
        loading = true
        defer { loading = false }
        let res = await client.getWithRetry(
            url: "\(ShowcaseEndpoints.restBase)/posts/1",
            maxAttempts: 3,
            retryDelayMs: 150
        )
        retryCount = res.attempts
        latencyLabel = "\(res.latencyMs) ms"
        httpStatus = res.statusCode > 0 ? "HTTP \(res.statusCode)" : "NETWORK_ERROR"
        rawBody = String(res.body.prefix(400))
        if (200...299).contains(res.statusCode) {
            let title = (try? JSONSerialization.jsonObject(with: Data(res.body.utf8)) as? [String: Any])?["title"] as? String ?? "OK"
            statusBanner = "Retry OK (\(retryCount) attempts): \(title)"
        } else {
            statusBanner = res.error ?? "Retry failed (\(res.statusCode))"
        }
    }

    private func createPost() async {
        loading = true
        defer { loading = false }
        let res = await client.postJson(
            url: "\(ShowcaseEndpoints.restBase)/posts",
            payload: ["title": newPostTitle, "body": "Created by Oxium Showcase", "userId": 1],
            headers: ["X-Oxium-Showcase": "rest-post"]
        )
        retryCount = res.attempts
        latencyLabel = "\(res.latencyMs) ms"
        httpStatus = res.statusCode > 0 ? "HTTP \(res.statusCode)" : "NETWORK_ERROR"
        rawBody = String(res.body.prefix(400))
        if (200...299).contains(res.statusCode) {
            let idVal = (try? JSONSerialization.jsonObject(with: Data(res.body.utf8)) as? [String: Any])?["id"] ?? "?"
            statusBanner = "Created post id=\(idVal)"
        } else {
            statusBanner = res.error ?? "Create failed (\(res.statusCode))"
        }
    }

    private func callHttpbin() async {
        loading = true
        defer { loading = false }
        let res = await client.get(url: ShowcaseEndpoints.httpbinGet)
        retryCount = res.attempts
        latencyLabel = "\(res.latencyMs) ms"
        httpStatus = res.statusCode > 0 ? "HTTP \(res.statusCode)" : "NETWORK_ERROR"
        rawBody = String(res.body.prefix(400))
        if res.statusCode == 599 {
            statusBanner = "Blocked by Oxium Hermetic (599)"
        } else if (200...299).contains(res.statusCode) {
            statusBanner = "httpbin responded OK"
        } else {
            statusBanner = res.error ?? "Unmocked call (\(res.statusCode))"
        }
    }

    private func checkUser() async {
        loading = true
        defer { loading = false }
        let res = await client.get(url: "\(ShowcaseEndpoints.restBase)/users/1")
        retryCount = res.attempts
        latencyLabel = "\(res.latencyMs) ms"
        httpStatus = res.statusCode > 0 ? "HTTP \(res.statusCode)" : "NETWORK_ERROR"
        rawBody = String(res.body.prefix(400))
        if (200...299).contains(res.statusCode) {
            let name = (try? JSONSerialization.jsonObject(with: Data(res.body.utf8)) as? [String: Any])?["name"] as? String ?? "User"
            statusBanner = "User loaded: \(name)"
        } else {
            statusBanner = res.error ?? "Offline/Error (\(res.statusCode))"
        }
    }

    private func parsePosts(_ rawJson: String) -> [PostItem] {
        guard let arr = try? JSONSerialization.jsonObject(with: Data(rawJson.utf8)) as? [[String: Any]] else {
            return []
        }
        return arr.enumerated().map { idx, obj in
            PostItem(
                id: obj["id"] as? Int ?? (idx + 1),
                title: obj["title"] as? String ?? "Untitled",
                body: obj["body"] as? String ?? "",
                userId: obj["userId"] as? Int ?? 1
            )
        }
    }
}
