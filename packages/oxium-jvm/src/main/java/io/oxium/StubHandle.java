package io.oxium;

/**
 * Reference to a registered dynamic NetMock stub or sequence.
 */
public final class StubHandle {
    private final NativeSession session;
    private final String stubId;

    StubHandle(NativeSession session, String stubId) {
        this.session = session;
        this.stubId = stubId;
    }

    public String id() {
        return stubId;
    }

    public long callCount() {
        return session.stubCallCount(stubId);
    }

    NativeSession session() {
        return session;
    }
}
