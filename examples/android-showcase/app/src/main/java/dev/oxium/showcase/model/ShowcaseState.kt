package dev.oxium.showcase.model

enum class ShowcaseTab(val route: String, val label: String) {
    CONTROLS("controls", "Controls"),
    NETMOCK("netmock", "NetMock"),
    GRAPHQL("graphql", "GraphQL"),
    WEBSOCKET("websocket", "WS"),
    SETTINGS("settings", "Settings"),
}

enum class ThemeMode(val label: String) {
    SYSTEM("System"),
    LIGHT("Light"),
    DARK("Dark"),
}

data class PostItem(
    val id: Int,
    val title: String,
    val body: String,
    val userId: Int = 1,
)

data class CountryResult(
    val code: String,
    val name: String,
    val capital: String,
    val currency: String,
    val emoji: String,
)

data class WsLogEntry(
    val id: Long,
    val direction: String, // "IN" | "OUT" | "SYS"
    val payload: String,
)

data class HttpCallResult(
    val statusCode: Int,
    val body: String,
    val latencyMs: Long,
    val attempts: Int = 1,
    val error: String? = null,
)
