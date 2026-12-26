plugins {
    `java-library`
    `maven-publish`
}

group = "io.oxium"
version = "0.11.1"

java {
    toolchain {
        languageVersion.set(JavaLanguageVersion.of(17))
    }
    withSourcesJar()
    withJavadocJar()
}

repositories {
    mavenCentral()
}

dependencies {
    testImplementation("org.junit.jupiter:junit-jupiter:5.11.4")
}

tasks.test {
    useJUnitPlatform()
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
        create<MavenPublication>("mavenJava") {
            from(components["java"])
            artifactId = "oxium"
            pom {
                name.set("Oxium JVM SDK")
                description.set("Zero-logic Java bindings for the Oxium deterministic mobile UI & NetMock automation engine.")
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
