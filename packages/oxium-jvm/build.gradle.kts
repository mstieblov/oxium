import com.vanniktech.maven.publish.JavaLibrary
import com.vanniktech.maven.publish.JavadocJar
import com.vanniktech.maven.publish.SourcesJar

plugins {
    `java-library`
    id("com.vanniktech.maven.publish") version "0.37.0"
}

group = System.getenv("OXIUM_MAVEN_GROUP")?.takeIf { it.isNotBlank() } ?: "io.github.mstieblov"
version = "1.3.0"

java {
    toolchain {
        languageVersion.set(JavaLanguageVersion.of(17))
    }
}

repositories {
    mavenCentral()
}

dependencies {
    testImplementation("org.junit.jupiter:junit-jupiter:6.1.3")
    testRuntimeOnly("org.junit.platform:junit-platform-launcher")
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

mavenPublishing {
    configure(JavaLibrary(javadocJar = JavadocJar.Javadoc(), sourcesJar = SourcesJar.Sources()))
    publishToMavenCentral()
    if (!providers.gradleProperty("signingInMemoryKey").orNull.isNullOrBlank() ||
        !System.getenv("ORG_GRADLE_PROJECT_signingInMemoryKey").isNullOrBlank()
    ) {
        signAllPublications()
    }

    coordinates(group.toString(), "oxium", version.toString())

    pom {
        name.set("Oxium JVM SDK")
        description.set("Zero-logic Java bindings for the Oxium deterministic mobile UI & NetMock automation engine.")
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
