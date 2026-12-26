package io.oxium;

import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;

/**
 * Immutable cross-platform UI selector serialized to Oxium's binary-core JSON schema.
 */
public final class Selector {
    private final String json;

    private Selector(String json) {
        this.json = json;
    }

    public String toJson() {
        return json;
    }

    @Override
    public String toString() {
        return json;
    }

    private static String kv(String kind, String value) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("kind", kind);
        m.put("value", value);
        return OxiumJson.encode(m);
    }

    public static Selector testId(String id) {
        return new Selector(kv("test_id", id));
    }

    public static Selector text(String text) {
        return new Selector(kv("text", text));
    }

    public static Selector textContains(String substring) {
        return new Selector(kv("text_contains", substring));
    }

    public static Selector label(String label) {
        return new Selector(kv("label", label));
    }

    public static Selector placeholder(String placeholder) {
        return new Selector(kv("placeholder", placeholder));
    }

    public static Selector role(String role) {
        return new Selector(kv("role", role));
    }

    public static Selector all(Selector... selectors) {
        Objects.requireNonNull(selectors, "selectors must not be null");
        if (selectors.length == 0) {
            throw new IllegalArgumentException("Selector.all() requires at least one selector");
        }
        StringBuilder sb = new StringBuilder("{\"kind\":\"all\",\"value\":[");
        for (int i = 0; i < selectors.length; i++) {
            if (i > 0) sb.append(',');
            sb.append(Objects.requireNonNull(selectors[i], "selector element must not be null").json);
        }
        sb.append("]}");
        return new Selector(sb.toString());
    }

    public static Selector within(Selector ancestor, Selector target) {
        Objects.requireNonNull(ancestor, "ancestor selector must not be null");
        Objects.requireNonNull(target, "target selector must not be null");
        return new Selector("{\"kind\":\"within\",\"value\":{\"ancestor\":" + ancestor.json + ",\"target\":" + target.json + "}}");
    }

    public Selector and(Selector other) {
        return all(this, other);
    }

    public Selector withinAncestor(Selector ancestor) {
        return within(ancestor, this);
    }

    public static Selector roleAndText(String role, String text) {
        return new Selector(OxiumJson.encode(Map.of(
                "kind", "all",
                "value", List.of(
                        Map.of("kind", "role", "value", role),
                        Map.of("kind", "text", "value", text)
                )
        )));
    }
}
