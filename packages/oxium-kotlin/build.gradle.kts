plugins {
    kotlin("jvm") version "2.1.0"
    `maven-publish`
}

group = "io.oxium"
version = "0.11.1"

repositories {
    mavenCentral()
}

dependencies {
    api("io.oxium:oxium:0.11.1")
    testImplementation(kotlin("test"))
}

kotlin {
    jvmToolchain(17)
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
