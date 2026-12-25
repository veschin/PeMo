# Java sample -- versions-service

Source: `fixtures/versions-service`
Origin: `ssh://git@gitlab.example.com:12888/demo/versions-service.git`

## Build and runtime

| Item | Version |
|---|---|
| Build tool | Gradle Wrapper `8.4` (`gradle-8.4-bin.zip`) |
| Builder image (Dockerfile default) | `gradle:8.4-jdk21` |
| Runtime image (Dockerfile default) | `gitlab.example.com:4567/demo/ci-templates/openjre:21-temurin-ubuntu` |
| Jib plugin | `3.4.4` |
| Jib from image (build.gradle default) | `gitlab.example.com:4567/demo/ci-templates/openjre:17.0.6-temurin-22.04.0-ubuntu` |
| Shared CI gradle template | `demo/ci-templates` ref `1.5.2`, default image `gradle:7.6.0-jdk17` |
| Java package | `com.example.versions.service` |
| App port | `8080` |
| Maven repository | `https://nexus.example.com/repository/erir/` |

Note: Dockerfile defaults to JDK 21, while the shared CI template and the Jib
default point to JDK 17. Group-level CI variables may override. Verify the
actual `BUILDER_IMAGE` and `JIB_FROM_IMAGE` before locking a sandbox image.

## Libraries

Spring Boot `3.5.16`, Spring Cloud `2025.0.3`, Spring Security OAuth2 Resource
Server, OpenFeign `4.2.1`, Feign Jackson `13.5`, Jackson `2.21.7`,
Tomcat Embed `11.0.25`, Lombok `1.18.36`, MapStruct `1.6.3` with binding
`0.2.0`, JUnit `4.13.2` plus `spring-boot-starter-test` (JUnit 5), Mockito
(`MockitoExtension`), JaCoCo, Checkstyle, Sonar plugin `4.4.1.3373`,
Springdoc OpenAPI `2.7.0`, Micrometer Prometheus `1.13.4`, SnakeYAML `2.4`,
`java-jwt` `4.5.0`, BouncyCastle `1.85`, Commons IO `2.18.0`,
Commons FileUpload `1.6.0`, Spring dependency-management `1.1.7`.

Build command from Dockerfile:
`gradle --no-daemon $EXTA_GRADLE_PARAMS build sonarqube ...`

Tests use JUnit 5 (`org.junit.jupiter`) and `@ExtendWith(MockitoExtension.class)`,
with JUnit 4 present as a compatibility dependency.

## Layout

Single-module Spring Boot service: `src/main/java`, `src/test/java`,
`config/checkstyle`, `ci/helm`, `ci/deploy`, `gradle/wrapper`.
See `source-tree.txt`.

Copied files: `build.gradle`, `gradle.properties`, `settings.gradle`,
`gradle-wrapper.properties`, `Dockerfile`.
