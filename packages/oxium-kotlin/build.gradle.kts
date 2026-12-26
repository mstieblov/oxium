plugins {
    kotlin("jvm") version "2.1.0"
    `maven-publish`
}

group = "io.oxium"
version = "0.11.1"

repositories {
    mavenLocal()
    mavenCentral()
}

dependencies {
    api("io.oxium:oxium:0.11.1")
    testImplementation(kotlin("test"))
}

kotlin {
    jvmToolchain(17)
}

tasks.test {
    val explicitProp = System.getProperty("oxium.native.path")
    val explicitEnv = System.getenv("OXIUM_NATIVE_PATH")
    if (explicitProp.isNullOrBlank() && explicitEnv.isNullOrBlank()) {
        val libName = System.mapLibraryName("oxium_jvm")
        systemProperty(
            "oxium.native.path",
            rootProject.file("../../target/debug/$libName").absolutePath
        )
    } else if (!explicitProp.isNullOrBlank()) {
        systemProperty("oxium.native.path", explicitProp)
    }
}

publishing {
    publications {
        create<MavenPublication>("mavenKotlin") {
            from(components["java"])
            artifactId = "oxium-kotlin"
            pom {
                name.set("Oxium Kotlin DSL")
                description.set("Idiomatic Kotlin DSL layered over io.oxium:oxium.")
                url.set("https://github.com/mstieblov/oxium")
                licenses {
                    license {
                        name.set("Apache-2.0 OR MIT")
                        url.set("https://github.com/mstieblov/oxium/blob/main/LICENSE-APACHE")
                    }
                }
            }
        }
    }
}
