ARG NODE_IMAGE=gitlab.example.com:4567/demo/ci-templates/node:20.20.0-astra1.8.5
ARG APACHE_IMAGE=gitlab.example.com:4567/demo/ci-templates/apache:2.4.65-astra1.8.5
FROM $NODE_IMAGE as builder
WORKDIR /app
COPY . .
RUN yarn install
RUN yarn build:prod --env previewName=$REVIEW_NAME

# stage 2
FROM $APACHE_IMAGE
COPY --from=builder --chown=13767:13767 /app/dist /var/www/html
RUN chown -R 13767:13767 \
      /var/www/html \
      /var/log/apache2 \
      /etc/apache2
COPY --chown=13767:13767 etc/apache2/apache2.conf /etc/apache2/apache2.conf
COPY --chown=13767:13767 etc/apache2/sites-available/000-default.conf /etc/apache2/sites-available/000-default.conf
RUN a2dissite 000-default 2>/dev/null || true && a2ensite 000-default
RUN ln -snf /usr/share/zoneinfo/$TZ /etc/localtime && echo "$TZ" > /etc/timezone
USER 13767
CMD ["apache2ctl", "-D", "FOREGROUND"]
