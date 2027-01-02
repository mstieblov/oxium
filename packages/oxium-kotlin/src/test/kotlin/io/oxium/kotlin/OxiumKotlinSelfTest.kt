package io.oxium.kotlin

/**
 * End-to-end verification suite exercising the idiomatic Kotlin DSL against
 * Oxium's built-in `virtual_loopback` target.
 */
fun main() {
    println("Running Oxium Kotlin DSL E2E tests...")
    oxiumSession(target = "virtual") {
        check(app.platform() == "virtual_loopback") { "Expected virtual_loopback, got ${app.platform()}" }
        app.beginTest("kotlin_dsl_flow")

        val healthStub = net.stub("GET", "/v1/health") {
            status(200)
            json(mapOf("ok" to true, "sdk" to "kotlin"))
        }
        check(healthStub.id().isNotBlank()) { "Stub id must be non-blank" }

        val retryStub = net.sequence("POST", "/v2/payments") {
            respond(503, mapOf("error" to "gateway_timeout"))
            respond(200, mapOf("message" to "Payment confirmed"))
        }
        check(retryStub.id().isNotBlank()) { "Sequence stub id must be non-blank" }

        val channel = net.wsChannel("/ws/updates") {
            addAutoReply("hello", "world")
            pushText("{\"ok\":true}")
        }
        check(channel.id().isNotBlank()) { "WS channel id must be non-blank" }
        channel.close()

        expect(net).toHaveNoUnmockedRequests(1000)

        // AAOS multi-display scoping & car_service helpers (virtual loopback smoke check)
        check(app.getActiveDisplay() == null) { "Expected default display to be null" }
        app.onDisplay(2) {
            check(getActiveDisplay() == 2) { "Expected active display 2 inside onDisplay" }
        }
        check(app.getActiveDisplay() == null) { "Expected active display restored after onDisplay" }
        app.setDrivingState(DrivingState.PARKED)
        app.setDrivingState(DrivingState.DRIVE)
        app.setDrivingState(DrivingState.IDLING)
        app.carRotary(clockwise = true, steps = 2)
        val doJson = app.distractionOptimizedActivitiesJson("com.example.carapp")
        check(doJson == "[]") { "Expected empty DO list on virtual target, got $doJson" }

        net.resetTestScope()
        app.finishTest(true)
    }
    println("ALL KOTLIN DSL E2E TESTS PASSED.")
}
