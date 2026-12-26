package io.oxium;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Per-device isolated NetMock (WireMock + WebSocket + network condition shaping) facade.
 */
public final class NetMock {
    private final NativeSession session;

    NetMock(NativeSession session) {
        this.session = session;
    }

    public NativeSession nativeSession() { return session; }
    public String proxyUrl() { return session.proxyUrl(); }

    public StubHandle registerRawStub(String mappingJson) {
        String id = session.registerStubJson(mappingJson);
        return new StubHandle(session, id);
    }

    public StubBuilder stub(String method, String urlPath) {
        return new StubBuilder(session, method, urlPath);
    }

    public SequenceBuilder sequence(String method, String urlPath) {
        return new SequenceBuilder(session, method, urlPath);
    }

    public int loadWiremockDir(String dirPath) {
        return session.loadWiremockDir(dirPath);
    }

    public void setMode(String mode) {
        session.setNetworkMode(mode);
    }

    public void setConditions(boolean offline, long latencyMs, int downloadKbps, int uploadKbps, int packetLossPercent) {
        session.setNetworkConditions(offline, latencyMs, downloadKbps, uploadKbps, packetLossPercent);
    }

    public void clearConditions() {
        session.clearNetworkConditions();
    }

    public void addPassthroughHost(String hostPattern) {
        session.addPassthroughHost(hostPattern);
    }

    public void addIdleIgnoreUrl(String pattern) {
        session.addIdleIgnoreUrl(pattern);
    }

    public void resetTestScope() {
        session.resetTestScope();
    }

    public String capturedExchangesJson() {
        return session.capturedExchangesJson();
    }

    public WsChannel ws(String urlPath) {
        return ws(urlPath, null);
    }

    public WsChannel ws(String urlPath, String host) {
        String id = session.registerWsChannel(urlPath, host);
        return new WsChannel(session, id);
    }

    public String capturedWsFramesJson() {
        return session.capturedWsFramesJson();
    }

    public static final class WsChannel {
        private final NativeSession session;
        private final String id;

        WsChannel(NativeSession session, String id) {
            this.session = session;
            this.id = id;
        }

        public String id() { return id; }
        public void pushText(String text) { session.wsPushText(id, text); }
        public void addAutoReply(String matchSubstring, String replyPayload) { session.wsAddAutoReply(id, matchSubstring, replyPayload); }
        public void close() { session.wsClose(id); }
    }

    public static final class StubBuilder {
        private final NativeSession session;
        private final String method;
        private final String urlPath;
        private int status = 200;
        private Object jsonBody;
        private String body;
        private final Map<String, String> headers = new LinkedHashMap<>();
        private Integer fixedDelayMs;

        StubBuilder(NativeSession session, String method, String urlPath) {
            this.session = session;
            this.method = method;
            this.urlPath = urlPath;
        }

        public StubBuilder status(int status) { this.status = status; return this; }
        public StubBuilder jsonBody(Object jsonBody) { this.jsonBody = jsonBody; return this; }
        public StubBuilder body(String body) { this.body = body; return this; }
        public StubBuilder header(String name, String value) { this.headers.put(name, value); return this; }
        public StubBuilder fixedDelayMs(int delayMs) { this.fixedDelayMs = delayMs; return this; }

        public StubHandle register() {
            Map<String, Object> req = new LinkedHashMap<>();
            req.put("method", method);
            req.put("urlPath", urlPath);

            Map<String, Object> resp = new LinkedHashMap<>();
            resp.put("status", status);
            if (jsonBody != null) {
                resp.put("jsonBody", jsonBody);
            } else if (body != null) {
                resp.put("body", body);
            }
            if (!headers.isEmpty()) {
                resp.put("headers", headers);
            }
            if (fixedDelayMs != null) {
                resp.put("fixedDelayMilliseconds", fixedDelayMs);
            }

            Map<String, Object> mapping = new LinkedHashMap<>();
            mapping.put("request", req);
            mapping.put("response", resp);
            String id = session.registerStubJson(OxiumJson.encode(mapping));
            return new StubHandle(session, id);
        }
    }

    public static final class SequenceBuilder {
        private static final AtomicLong SEQ_COUNTER = new AtomicLong(1);
        private final NativeSession session;
        private final String method;
        private final String urlPath;
        private final List<Map<String, Object>> responses = new ArrayList<>();
        private final Map<String, String> defaultHeaders = new LinkedHashMap<>();
        private Integer defaultDelayMs;

        SequenceBuilder(NativeSession session, String method, String urlPath) {
            this.session = session;
            this.method = method;
            this.urlPath = urlPath;
        }

        public SequenceBuilder header(String name, String value) {
            this.defaultHeaders.put(name, value);
            return this;
        }

        public SequenceBuilder fixedDelayMs(int delayMs) {
            this.defaultDelayMs = delayMs;
            return this;
        }

        public SequenceBuilder thenRespond(int status, Object jsonBody) {
            Map<String, Object> resp = new LinkedHashMap<>();
            resp.put("status", status);
            if (jsonBody != null) {
                resp.put("jsonBody", jsonBody);
            }
            if (!defaultHeaders.isEmpty()) {
                resp.put("headers", new LinkedHashMap<>(defaultHeaders));
            }
            if (defaultDelayMs != null) {
                resp.put("fixedDelayMilliseconds", defaultDelayMs);
            }
            responses.add(resp);
            return this;
        }

        public SequenceBuilder thenRespondBody(int status, String body) {
            Map<String, Object> resp = new LinkedHashMap<>();
            resp.put("status", status);
            if (body != null) {
                resp.put("body", body);
            }
            if (!defaultHeaders.isEmpty()) {
                resp.put("headers", new LinkedHashMap<>(defaultHeaders));
            }
            if (defaultDelayMs != null) {
                resp.put("fixedDelayMilliseconds", defaultDelayMs);
            }
            responses.add(resp);
            return this;
        }

        public StubHandle register() {
            if (responses.isEmpty()) {
                throw new IllegalStateException("SequenceBuilder requires at least one thenRespond() step");
            }
            String scenarioName = "oxium_seq_" + SEQ_COUNTER.getAndIncrement() + "_" + method + "_" + urlPath.replaceAll("[^a-zA-Z0-9]+", "_");
            String firstId = null;
            for (int i = 0; i < responses.size(); i++) {
                Map<String, Object> req = new LinkedHashMap<>();
                req.put("method", method);
                req.put("urlPath", urlPath);

                Map<String, Object> mapping = new LinkedHashMap<>();
                mapping.put("scenarioName", scenarioName);
                mapping.put("requiredScenarioState", i == 0 ? "Started" : "step_" + i);
                if (i + 1 < responses.size()) {
                    mapping.put("newScenarioState", "step_" + (i + 1));
                }
                mapping.put("request", req);
                mapping.put("response", responses.get(i));

                String id = session.registerStubJson(OxiumJson.encode(mapping));
                if (firstId == null) {
                    firstId = id;
                }
            }
            return new StubHandle(session, firstId);
        }
    }
}
