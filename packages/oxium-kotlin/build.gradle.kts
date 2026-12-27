import com.vanniktech.maven.publish.JavadocJar
import com.vanniktech.maven.publish.KotlinJvm
import com.vanniktech.maven.publish.SonatypeHost

plugins {
    kotlin("jvm") version "2.1.0"
    id("com.vanniktech.maven.publish") version "0.30.0"
}

group = System.getenv("OXIUM_MAVEN_GROUP")?.takeIf { it.isNotBlank() } ?: "io.github.mstieblov"
version = "0.11.1"

repositories {
    mavenLocal()
    mavenCentral()
}

dependencies {
    api("${group}:oxium:${version}")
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

mavenPublishing {
    configure(KotlinJvm(javadocJar = JavadocJar.Empty(), sourcesJar = true))
    publishToMavenCentral(SonatypeHost.CENTRAL_PORTAL)
    if (!providers.gradleProperty("signingInMemoryKey").orNull.isNullOrBlank() ||
        !System.getenv("ORG_GRADLE_PROJECT_signingInMemoryKey").isNullOrBlank()
    ) {
        signAllPublications()
    }

    coordinates(group.toString(), "oxium-kotlin", version.toString())

    pom {
        name.set("Oxium Kotlin DSL")
        description.set("Idiomatic Kotlin DSL layered over Oxium's zero-logic JVM SDK.")
        inceptionYear.set("2026")
        url.set("https://github.com/mstieblov/oxium")
        licenses {
            license {
                name.set("Apache License, Version 2.0")
                url.set("https://www.apache.org/licenses/LICENSE-2.0.txt")
            }
            license {
                name.set("MIT License")
                url.set("https://opensource.org/licenses/MIT")
            }
        }
        developers {
            developer {
                id.set("mstieblov")
                name.set("Oxium Maintainers")
                url.set("https://github.com/mstieblov")
            }
        }
        scm {
            url.set("https://github.com/mstieblov/oxium")
            connection.set("scm:git:git://github.com/mstieblov/oxium.git")
            developerConnection.set("scm:git:ssh://git@github.com/mstieblov/oxium.git")
        }
    }
}
