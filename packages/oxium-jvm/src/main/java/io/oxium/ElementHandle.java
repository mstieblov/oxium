package io.oxium;

import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Objects;

/**
 * Handle to a UI element selector. Every method executes as a single atomic host-to-device
 * roundtrip with explicit deadline and quiescence verification inside Rust.
 */
public final class ElementHandle {
    private final NativeSession session;
    private final Selector selector;

    ElementHandle(NativeSession session, Selector selector) {
        this.session = session;
        this.selector = selector;
    }

    public Selector selector() {
        return selector;
    }

    public ElementHandle id(String childTestId) {
        return new ElementHandle(session, Selector.within(selector, Selector.testId(childTestId)));
    }

    public ElementHandle text(String childText) {
        return new ElementHandle(session, Selector.within(selector, Selector.text(childText)));
    }

    public String tap() { return tap(0); }
    public String tap(long timeoutMs) { return act(Map.of("op", "tap"), timeoutMs); }

    public String doubleTap() { return doubleTap(0); }
    public String doubleTap(long timeoutMs) { return act(Map.of("op", "double_tap"), timeoutMs); }

    public String longPress(int durationMs) { return longPress(durationMs, 0); }
    public String longPress(int durationMs, long timeoutMs) {
        return act(Map.of("op", "long_press", "duration_ms", durationMs), timeoutMs);
    }

    public String typeText(String text) { return typeText(text, true, null, 0); }
    public String typeText(String text, boolean clearFirst) { return typeText(text, clearFirst, null, 0); }
    public String typeText(String text, boolean clearFirst, String imeAction, long timeoutMs) {
        Map<String, Object> body = new LinkedHashMap<>();
        body.put("op", "type_text");
        body.put("text", text);
        body.put("clear_first", clearFirst);
        if (imeAction != null && !imeAction.isBlank()) {
            body.put("ime_action", imeAction);
        }
        return act(body, timeoutMs);
    }

    public String clearText() { return clearText(0); }
    public String clearText(long timeoutMs) { return act(Map.of("op", "clear_text"), timeoutMs); }

    public String swipe(int dx, int dy, int durationMs) { return swipe(dx, dy, durationMs, 0); }
    public String swipe(int dx, int dy, int durationMs, long timeoutMs) {
        return act(Map.of("op", "swipe", "dx", dx, "dy", dy, "duration_ms", durationMs), timeoutMs);
    }

    public String scrollUntilVisible(int maxSwipes, int dx, int dy, int durationMs) {
        return scrollUntilVisible(maxSwipes, dx, dy, durationMs, 0);
    }
    public String scrollUntilVisible(int maxSwipes, int dx, int dy, int durationMs, long timeoutMs) {
        return act(Map.of(
                "op", "scroll_until_visible",
                "max_swipes", maxSwipes,
                "dx", dx,
                "dy", dy,
                "duration_ms", durationMs
        ), timeoutMs);
    }

    public String pinch(int scalePercent, int durationMs) {
        return act(Map.of("op", "pinch", "scale_percent", scalePercent, "duration_ms", durationMs), 0);
    }

    public String setValue(String value) {
        return act(Map.of("op", "set_value", "value", value), 0);
    }

    public String dragTo(ElementHandle target, int durationMs) {
        Objects.requireNonNull(target, "target element must not be null");
        String actionJson = "{\"op\":\"drag_to\",\"target\":" + target.selector.toJson() + ",\"duration_ms\":" + durationMs + "}";
        return session.actJson(selector.toJson(), actionJson, 0);
    }

    public String customAction(String actionLabel) {
        return act(Map.of("op", "custom_action", "action_label", actionLabel), 0);
    }

    public String queryJson() {
        return session.queryElementJson(selector.toJson());
    }

    String expectCondition(Map<String, Object> fields, long timeoutMs) {
        Map<String, Object> body = new LinkedHashMap<>();
        body.put("op", "expect");
        body.putAll(fields);
        return act(body, timeoutMs);
    }

    private String act(Map<String, Object> action, long timeoutMs) {
        return session.actJson(selector.toJson(), OxiumJson.encode(action), timeoutMs);
    }
}
