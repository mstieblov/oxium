package dev.oxium.showcase.net

import dev.oxium.showcase.model.HttpCallResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import okhttp3.Call
import okhttp3.Callback
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume

object ShowcaseEndpoints {
    const val REST_BASE = "https://jsonplaceholder.typicode.com"
    const val HTTPBIN_GET = "https://httpbin.org/get?source=oxium_showcase"
    const val GRAPHQL_URL = "https://countries.trevorblades.com/graphql"
    const val WS_ECHO_URL = "wss://echo.websocket.org"
}

class ShowcaseClient {
    private val jsonMediaType = "application/json; charset=utf-8".toMediaType()

    val httpClient: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(8, TimeUnit.SECONDS)
        .readTimeout(10, TimeUnit.SECONDS)
        .writeTimeout(10, TimeUnit.SECONDS)
        .retryOnConnectionFailure(false)
        .build()

    suspend fun get(url: String, headers: Map<String, String> = emptyMap()): HttpCallResult {
        val reqBuilder = Request.Builder().url(url).get()
        headers.forEach { (k, v) -> reqBuilder.addHeader(k, v) }
        return executeCancellable(reqBuilder.build())
    }

    suspend fun getWithRetry(
        url: String,
        maxAttempts: Int = 3,
        retryDelayMs: Long = 150L,
    ): HttpCallResult = withContext(Dispatchers.IO) {
        val start = System.currentTimeMillis()
        var lastResult: HttpCallResult? = null
        for (attempt in 1..maxAttempts) {
            val result = get(url)
            lastResult = result.copy(
                attempts = attempt,
                latencyMs = System.currentTimeMillis() - start,
            )
            if (result.statusCode in 200..299 || result.statusCode == 599) {
                return@withContext lastResult
            }
            if (result.statusCode in setOf(500, 502, 503, 504) || result.statusCode == 0) {
                if (attempt < maxAttempts) {
                    delay(retryDelayMs)
                    continue
                }
            }
            return@withContext lastResult
        }
        lastResult ?: HttpCallResult(
            statusCode = 0,
            body = "",
            latencyMs = System.currentTimeMillis() - start,
            attempts = maxAttempts,
            error = "No response",
        )
    }

    suspend fun postJson(
        url: String,
        jsonBody: JSONObject,
        headers: Map<String, String> = emptyMap(),
    ): HttpCallResult {
        val reqBuilder = Request.Builder()
            .url(url)
            .post(jsonBody.toString().toRequestBody(jsonMediaType))
            .addHeader("Accept", "application/json")
        headers.forEach { (k, v) -> reqBuilder.addHeader(k, v) }
        return executeCancellable(reqBuilder.build())
    }

    private suspend fun executeCancellable(request: Request): HttpCallResult =
        suspendCancellableCoroutine { cont ->
            val start = System.currentTimeMillis()
            val call = httpClient.newCall(request)
            cont.invokeOnCancellation { call.cancel() }
            call.enqueue(
                object : Callback {
                    override fun onFailure(call: Call, e: IOException) {
                        if (!cont.isActive) return
                        cont.resume(
                            HttpCallResult(
                                statusCode = 0,
                                body = "",
                                latencyMs = System.currentTimeMillis() - start,
                                error = e.message ?: e.javaClass.simpleName,
                            ),
                        )
                    }

                    override fun onResponse(call: Call, response: Response) {
                        response.use { resp ->
                            val body = try {
                                resp.body?.string().orEmpty()
                            } catch (e: IOException) {
                                if (cont.isActive) {
                                    cont.resume(
                                        HttpCallResult(
                                            statusCode = 0,
                                            body = "",
                                            latencyMs = System.currentTimeMillis() - start,
                                            error = e.message ?: e.javaClass.simpleName,
                                        ),
                                    )
                                }
                                return
                            }
                            if (!cont.isActive) return
                            cont.resume(
                                HttpCallResult(
                                    statusCode = resp.code,
                                    body = body,
                                    latencyMs = System.currentTimeMillis() - start,
                                ),
                            )
                        }
                    }
                },
            )
        }

    fun shutdown() {
        httpClient.dispatcher.cancelAll()
        httpClient.dispatcher.executorService.shutdown()
        httpClient.connectionPool.evictAll()
    }

    fun openWebSocket(
        url: String,
        onOpen: (Response) -> Unit,
        onMessage: (String) -> Unit,
        onClosing: (Int, String) -> Unit,
        onClosed: (Int, String) -> Unit,
        onFailure: (Throwable, Response?) -> Unit,
    ): WebSocket {
        val request = Request.Builder().url(url).build()
        return httpClient.newWebSocket(
            request,
            object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) {
                    onOpen(response)
                }

                override fun onMessage(webSocket: WebSocket, text: String) {
                    onMessage(text)
                }

                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                    onClosing(code, reason)
                }

                override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                    onClosed(code, reason)
                }

                override fun onFailure(
                    webSocket: WebSocket,
                    t: Throwable,
                    response: Response?,
                ) {
                    onFailure(t, response)
                }
            },
        )
    }
}
