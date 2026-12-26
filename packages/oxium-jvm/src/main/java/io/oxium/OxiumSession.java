package io.oxium;

/**
 * Connected Oxium session bundling the UI driver ({@link #app()}) and isolated {@link #net()} proxy.
 */
public final class OxiumSession implements AutoCloseable {
    private final NativeSession nativeSession;
    private final AppDriver app;
    private final NetMock net;

    OxiumSession(NativeSession nativeSession) {
        this.nativeSession = nativeSession;
        this.app = new AppDriver(nativeSession);
        this.net = new NetMock(nativeSession);
    }

    public AppDriver app() { return app; }
    public NetMock net() { return net; }
    public NativeSession nativeSession() { return nativeSession; }

    @Override
    public void close() {
        nativeSession.close();
    }
}
