package io.oxium;

/**
 * Assertion error raised when an Oxium UI action, quiescence gate, or NetMock expectation fails.
 */
public class OxiumAssertionError extends AssertionError {
    public OxiumAssertionError(String message) {
        super(message);
    }
}
