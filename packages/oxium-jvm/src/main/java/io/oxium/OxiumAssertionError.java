package io.oxium;

/**
 * Assertion error raised when an Oxium UI action, quiescence gate, or NetMock expectation fails.
 */
public class OxiumAssertionError extends AssertionError {
    private static final long serialVersionUID = 1L;

    public OxiumAssertionError(String message) {
        super(message);
    }
}
