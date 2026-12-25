# Java sample

Representative build and test stack for a Java fixture service.

## Build and runtime

| Item | Version |
|---|---|
| Build tool | Gradle Wrapper `8.4` |
| JDK | `21` |
| App port | `8080` |
| Verification | `javac` + `java` under the sandbox limit, or Gradle when limits allow |

## Libraries

Spring Boot `3.5.16`, Spring Cloud `2025.0.3`, Spring Security OAuth2 Resource
Server, OpenFeign `4.2.1`, Jackson `2.21.7`, Tomcat Embed `11.0.25`,
Lombok `1.18.36`, MapStruct `1.6.3`, JUnit `4.13.2` plus
`spring-boot-starter-test` (JUnit 5), Mockito, JaCoCo, Checkstyle,
Springdoc OpenAPI `2.7.0`, Micrometer Prometheus `1.13.4`, SnakeYAML `2.4`,
BouncyCastle `1.85`.

Tests use JUnit 5 and Mockito, with JUnit 4 present as a compatibility
dependency. Fixture DTOs and a `scripts/check_java.sh` verification script live
in `tests/fixtures/java-fix/`.
