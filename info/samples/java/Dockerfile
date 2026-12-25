ARG BUILDER_IMAGE=gradle:8.4-jdk21
ARG JIB_FROM_IMAGE=gitlab.example.com:4567/demo/ci-templates/openjre:21-temurin-ubuntu


FROM $BUILDER_IMAGE as builder
#Важно указать верное название, чтобы не использовались по ошибке
# вспомогательные джар-файлы
ARG BOOT_JAR_NAME=versions-service.jar
ARG MAVEN_RESOLVE_REPO=https://nexus.example.com/repository/erir/
ARG MAVEN_RESOLVE_USER
ARG MAVEN_RESOLVE_PASSWORD
ARG KANIKO_TAG=1.0.0-SNAPSHOT
ARG SONAR_URL=https://sonar.example.com
ARG SONAR_TOKEN
ARG SONAR_PROJECTKEY=erir-versions-service
ARG EXTA_GRADLE_PARAMS=""

ENV MAVEN_RESOLVE_REPO=$MAVEN_RESOLVE_REPO
ENV MAVEN_RESOLVE_USER=$MAVEN_RESOLVE_USER
ENV MAVEN_RESOLVE_PASSWORD=$MAVEN_RESOLVE_PASSWORD

WORKDIR /build
ADD . .
RUN gradle \
      --no-daemon $EXTA_GRADLE_PARAMS \
      build \
      sonarqube \
      -Dsonar.projectVersion=$KANIKO_TAG -Dsonar.projectKey=$SONAR_PROJECTKEY -Dsonar.host.url=$SONAR_URL -Dsonar.login=$SONAR_TOKEN

# Разбираем полученный jar-файл по слоям (список слоев командой list)
RUN java -Djarmode=layertools -jar "build/libs/$BOOT_JAR_NAME" extract

########################################################################################################################

FROM $JIB_FROM_IMAGE as runner

WORKDIR /app
COPY --from=builder /build/dependencies/ ./
RUN true
COPY --from=builder /build/spring-boot-loader/ ./
RUN true
COPY --from=builder /build/snapshot-dependencies/ ./
RUN true
COPY --from=builder /build/application/ ./

ENV JVM_FLAGS="-XX:+ExitOnOutOfMemoryError"

ENTRYPOINT java $JVM_FLAGS org.springframework.boot.loader.launch.JarLauncher
