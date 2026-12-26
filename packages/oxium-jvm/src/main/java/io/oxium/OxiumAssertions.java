package io.oxium;

import java.util.LinkedHashMap;
import java.util.Map;

/**
 * Playwright / pytest-style auto-retrying assertions evaluated inside Rust's quiescence loop.
 */
public final class OxiumAssertions {
    private OxiumAssertions() {}

    public static ElementAssertion expect(ElementHandle element) {
        return new ElementAssertion(element);
    }

    public static StubAssertion expect(StubHandle stub) {
        return new StubAssertion(stub);
    }

    public static NetworkAssertion expect(NetMock net) {
        return new NetworkAssertion(net);
    }

    public static final class ElementAssertion {
        private final ElementHandle element;

        ElementAssertion(ElementHandle element) {
            this.element = element;
        }

        public void toBeVisible() { toBeVisible(0); }
        public void toBeVisible(long timeoutMs) { element.expectCondition(Map.of("condition", "to_be_visible"), timeoutMs); }

        public void notToBeVisible() { notToBeVisible(0); }
        public void notToBeVisible(long timeoutMs) { element.expectCondition(Map.of("condition", "not_to_be_visible"), timeoutMs); }

        public void toBeEnabled() { toBeEnabled(0); }
        public void toBeEnabled(long timeoutMs) { element.expectCondition(Map.of("condition", "to_be_enabled"), timeoutMs); }

        public void toBeDisabled() { toBeDisabled(0); }
        public void toBeDisabled(long timeoutMs) { element.expectCondition(Map.of("condition", "to_be_disabled"), timeoutMs); }

        public void toBeChecked() { toBeChecked(0); }
        public void toBeChecked(long timeoutMs) { element.expectCondition(Map.of("condition", "to_be_checked"), timeoutMs); }

        public void notToBeChecked() { notToBeChecked(0); }
        public void notToBeChecked(long timeoutMs) { element.expectCondition(Map.of("condition", "not_to_be_checked"), timeoutMs); }

        public void toBeFocused() { toBeFocused(0); }
        public void toBeFocused(long timeoutMs) { element.expectCondition(Map.of("condition", "to_be_focused"), timeoutMs); }

        public void toHaveText(String expected) { toHaveText(expected, 0); }
        public void toHaveText(String expected, long timeoutMs) {
            element.expectCondition(Map.of("condition", "to_have_text", "expected", expected), timeoutMs);
        }

        public void toContainText(String substring) { toContainText(substring, 0); }
        public void toContainText(String substring, long timeoutMs) {
            element.expectCondition(Map.of("condition", "to_contain_text", "substring", substring), timeoutMs);
        }

        public void toMatchText(String pattern) { toMatchText(pattern, 0); }
        public void toMatchText(String pattern, long timeoutMs) {
            element.expectCondition(Map.of("condition", "to_match_text", "pattern", pattern), timeoutMs);
        }

        public void toHaveCount(int count) { toHaveCount(count, 0); }
        public void toHaveCount(int count, long timeoutMs) {
            element.expectCondition(Map.of("condition", "to_have_count", "count", count), timeoutMs);
        }
    }

    public static final class StubAssertion {
        private final StubHandle stub;

        StubAssertion(StubHandle stub) {
            this.stub = stub;
        }

        public void toHaveBeenCalled(long times) { toHaveBeenCalled(times, 0); }
        public void toHaveBeenCalled(long times, long timeoutMs) {
            Map<String, Object> body = new LinkedHashMap<>();
            body.put("kind", "stub_called");
            body.put("stub_id", stub.id());
            body.put("times", times);
            stub.session().expectNetworkJson(OxiumJson.encode(body), timeoutMs);
        }

        public void toHaveBeenCalledAtLeast(long minTimes) { toHaveBeenCalledAtLeast(minTimes, 0); }
        public void toHaveBeenCalledAtLeast(long minTimes, long timeoutMs) {
            Map<String, Object> body = new LinkedHashMap<>();
            body.put("kind", "stub_called");
            body.put("stub_id", stub.id());
            body.put("min_times", minTimes);
            stub.session().expectNetworkJson(OxiumJson.encode(body), timeoutMs);
        }
    }

    public static final class NetworkAssertion {
        private final NetMock net;

        NetworkAssertion(NetMock net) {
            this.net = net;
        }

        public void toHaveNoUnmockedRequests() { toHaveNoUnmockedRequests(0); }
        public void toHaveNoUnmockedRequests(long timeoutMs) {
            net.nativeSession().expectNetworkJson("{\"kind\":\"no_unmocked_requests\"}", timeoutMs);
        }

        public void toHaveCalled(String method, String urlPath, int times) {
            toHaveCalled(method, urlPath, times, 0);
        }
        public void toHaveCalled(String method, String urlPath, int times, long timeoutMs) {
            Map<String, Object> body = new LinkedHashMap<>();
            body.put("kind", "endpoint_called");
            body.put("method", method);
            body.put("url_path", urlPath);
            body.put("times", times);
            net.nativeSession().expectNetworkJson(OxiumJson.encode(body), timeoutMs);
        }
    }
}
