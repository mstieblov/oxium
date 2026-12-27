package io.oxium;

import java.net.InetSocketAddress;
import java.net.ProxySelector;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.Map;

import static io.oxium.OxiumAssertions.expect;

/**
 * End-to-end verification suite exercising the full JNI + Java core stack against
 * Oxium's built-in {@code virtual_loopback} target.
 */
public final class OxiumJvmSelfTest {
    private static int passed = 0;

    private static void check(boolean cond, String message) {
        if (!cond) {
            throw new AssertionError("FAILED: " + message);
        }
    }

    private static void runTest(String name, Runnable body) {
        body.run();
        passed++;
        System.out.println("  [PASS] " + name);
    }

    public static void main(String[] args) {
        System.out.println("Running Oxium JVM SDK E2E tests...");

        runTest("selector_json_encoding", () -> {
            check(Selector.testId("login_btn").toJson().equals("{\"kind\":\"test_id\",\"value\":\"login_btn\"}"),
                    "testId selector json mismatch");
            check(Selector.text("Pay").toJson().equals("{\"kind\":\"text\",\"value\":\"Pay\"}"),
                    "text selector json mismatch");
            check(Selector.roleAndText("button", "Pay Now").toJson().contains("\"kind\":\"all\""),
                    "roleAndText selector should produce all combinator");
            check(Selector.within(Selector.testId("card"), Selector.text("Buy")).toJson().contains("\"kind\":\"within\""),
                    "within selector json mismatch");
            boolean emptyAllThrew = false;
            try {
                Selector.all();
            } catch (IllegalArgumentException expected) {
                emptyAllThrew = true;
            }
            check(emptyAllThrew, "Selector.all() must reject empty array");
        });

        runTest("oxium_json_edge_cases", () -> {
            check("null".equals(OxiumJson.encode(Double.NaN)), "NaN must encode as null");
            check("null".equals(OxiumJson.encode(Double.POSITIVE_INFINITY)), "Infinity must encode as null");
            check("null".equals(OxiumJson.encode(Float.NEGATIVE_INFINITY)), "-Infinity must encode as null");
            check("[1,2,3]".equals(OxiumJson.encode(new int[]{1, 2, 3})), "int[] encoding mismatch");
            check("[true,false]".equals(OxiumJson.encode(new boolean[]{true, false})), "boolean[] encoding mismatch");
            check("[1.5,null]".equals(OxiumJson.encode(new double[]{1.5, Double.NaN})), "double[] encoding mismatch");
            check("\"a\\nb\\\"c\"".equals(OxiumJson.encode("a\nb\"c")), "string escaping mismatch");
        });

        try (OxiumSession oxium = Oxium.connectVirtualLoopback()) {
            AppDriver app = oxium.app();
            NetMock net = oxium.net();

            runTest("session_metadata_and_proxy", () -> {
                check("virtual_loopback".equals(app.platform()), "expected virtual_loopback platform, got " + app.platform());
                check(app.deviceId() != null && !app.deviceId().isBlank(), "deviceId must be non-empty");
                check(app.screenWidth() > 0 && app.screenHeight() > 0, "screen dimensions must be positive");
                check(net.proxyUrl() != null && net.proxyUrl().startsWith("http://"), "proxyUrl must start with http://");
            });

            runTest("netmock_stub_sequence_and_ws", () -> {
                app.beginTest("jvm_netmock_flow");
                net.setMode("hermetic");
                net.setConditions(false, 25, 1000, 500, 0);
                net.clearConditions();
                net.addPassthroughHost("localhost");
                net.addIdleIgnoreUrl("/telemetry");

                StubHandle stub = net.stub("GET", "/v1/health")
                        .status(200)
                        .jsonBody(Map.of("ok", true))
                        .header("X-Oxium", "jvm")
                        .register();
                check(stub.id() != null && !stub.id().isBlank(), "stub id must be non-empty");
                check(stub.callCount() == 0L, "fresh stub call count should be 0");

                StubHandle seq = net.sequence("POST", "/v2/payments")
                        .header("X-Seq", "1")
                        .fixedDelayMs(10)
                        .thenRespond(503, Map.of("error", "gateway_timeout"))
                        .thenRespond(200, Map.of("message", "Payment confirmed"))
                        .register();
                check(seq.id() != null && !seq.id().isBlank(), "sequence stub id must be non-empty");

                try {
                    URI proxyUri = URI.create(net.proxyUrl());
                    HttpClient http = HttpClient.newBuilder()
                            .proxy(ProxySelector.of(new InetSocketAddress(proxyUri.getHost(), proxyUri.getPort())))
                            .connectTimeout(Duration.ofSeconds(3))
                            .build();
                    HttpRequest req = HttpRequest.newBuilder(URI.create("http://api.selftest.local/v2/payments"))
                            .POST(HttpRequest.BodyPublishers.ofString("{}"))
                            .build();
                    HttpResponse<String> r1 = http.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
                    check(r1.statusCode() == 503, "first sequence call must return 503, got " + r1.statusCode());
                    check("1".equals(r1.headers().firstValue("X-Seq").orElse("")), "first sequence call must include X-Seq: 1 header");
                    check(r1.body().contains("gateway_timeout"), "first sequence body mismatch: " + r1.body());

                    HttpResponse<String> r2 = http.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
                    check(r2.statusCode() == 200, "second sequence call must return 200, got " + r2.statusCode());
                    check("1".equals(r2.headers().firstValue("X-Seq").orElse("")), "second sequence call must include X-Seq: 1 header");
                    check(r2.body().contains("Payment confirmed"), "second sequence body mismatch: " + r2.body());

                    // Sticky-last behavior: 3rd call repeats the final response (200)
                    HttpResponse<String> r3 = http.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
                    check(r3.statusCode() == 200, "third (sticky-last) sequence call must return 200, got " + r3.statusCode());
                    check(r3.body().contains("Payment confirmed"), "third sequence body mismatch: " + r3.body());
                    expect(seq).toHaveBeenCalled(3);

                    // Single-step sequence using thenRespondBody (omits responseSequence)
                    StubHandle singleBodySeq = net.sequence("GET", "/v2/single-body")
                            .thenRespondBody(202, "accepted-plain")
                            .register();
                    HttpResponse<String> sbResp = http.send(
                            HttpRequest.newBuilder(URI.create("http://api.selftest.local/v2/single-body")).GET().build(),
                            HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8)
                    );
                    check(sbResp.statusCode() == 202, "single-step thenRespondBody must return 202, got " + sbResp.statusCode());
                    check("accepted-plain".equals(sbResp.body()), "single-step thenRespondBody body mismatch: " + sbResp.body());
                    expect(singleBodySeq).toHaveBeenCalled(1);
                } catch (Exception e) {
                    throw new AssertionError("FAILED: sequence HTTP verification threw " + e, e);
                }

                StubHandle seq2 = net.sequence("POST", "/v2/payments")
                        .thenRespond(200, Map.of("message", "Second sequence"))
                        .register();
                check(!seq.id().equals(seq2.id()), "separate sequences must get distinct stub ids");

                NetMock.WsChannel ws = net.ws("/ws/ticker");
                check(ws.id() != null && !ws.id().isBlank(), "ws channel id must be non-empty");
                ws.addAutoReply("ping", "pong");
                ws.pushText("{\"event\":\"connected\"}");
                ws.close();
                check(net.capturedWsFramesJson().startsWith("["), "ws frames json must be an array");
                check(net.capturedExchangesJson().startsWith("["), "exchanges json must be an array");

                expect(net).toHaveNoUnmockedRequests(1000);
                net.resetTestScope();
                app.finishTest(true);
            });

            runTest("typed_error_mapping_across_jni", () -> {
                boolean gotArgErr = false;
                try {
                    net.setMode("bogus_mode");
                } catch (IllegalArgumentException expected) {
                    gotArgErr = true;
                }
                check(gotArgErr, "expected IllegalArgumentException for invalid network mode");

                boolean gotAssertionErr = false;
                try {
                    net.nativeSession().actJson(
                            Selector.testId("definitely_missing_element").toJson(),
                            "{\"op\":\"expect\",\"condition\":\"to_be_visible\"}",
                            150
                    );
                } catch (OxiumAssertionError expected) {
                    gotAssertionErr = true;
                }
                check(gotAssertionErr, "expected OxiumAssertionError for missing element assertion");

                boolean gotNegUserErr = false;
                try {
                    app.grantPermissionAsUser("android.permission.CAMERA", -1, null);
                } catch (IllegalArgumentException expected) {
                    gotNegUserErr = true;
                }
                check(gotNegUserErr, "expected IllegalArgumentException for negative userId");
            });

            runTest("device_controls_and_ui_loopback", () -> {
                app.setAppearance("dark");
                app.setFontScale(1.1f);
                app.setLocale("en_US");
                app.setTimezone("UTC");
                app.setLocation(37.7749, -122.4194);
                app.clearLocation();
                app.setBattery(85, true);
                app.setConnectivity(true, true, false);
                app.setClipboard("oxium-jvm");
                app.getClipboard();
                app.isKeyboardVisible();
                app.hideKeyboard();
                app.setOrientation("portrait");
                check("portrait".equals(app.getOrientation()), "orientation should be portrait");
                app.performGlobalAction("back");
                app.clearCache();
                check(app.listContexts().length >= 1, "listContexts should return at least 1 context");
                check(app.listDisplaysJson().startsWith("["), "listDisplaysJson should return array");
                byte[] png = app.screenshot();
                check(png != null && png.length > 0, "screenshot must return non-empty bytes");
                byte[] relPng = app.screenshot("oxium-rel-shot.png");
                check(relPng != null && relPng.length > 0, "relative screenshot path must work without parent dir");
                new java.io.File("oxium-rel-shot.png").delete();
                check(app.takeAccessibilityEventsJson().startsWith("["), "accessibility events must be array");
            });

            runTest("recording_and_suite_reports", () -> {
                app.startRecording();
                app.simulateVirtualTap((short) 100, (short) 200);
                String recordingJson = app.stopAndGenerateRecording("jvm_recorded_test");
                check(recordingJson.contains("jvm_recorded_test"), "recording JSON must include test name");
                String[] reportPaths = app.flushSuiteReports();
                check(reportPaths != null, "flushSuiteReports must not return null");
            });
        }

        runTest("closed_session_throws_oxium_exception", () -> {
            OxiumSession s = Oxium.connectVirtualLoopback();
            s.close();
            boolean threw = false;
            try {
                s.app().deviceId();
            } catch (OxiumException expected) {
                threw = true;
            }
            check(threw, "calling method on closed session must throw OxiumException");
        });

        System.out.println("ALL " + passed + " JAVA E2E TESTS PASSED.");
    }
}
