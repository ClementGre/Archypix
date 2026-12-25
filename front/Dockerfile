# Use a multi-stage build to create a small, optimized production image.

# 1. Build stage: Install dependencies and build the frontend application.
FROM node:24-alpine AS build
WORKDIR /app

# Copy package.json and pnpm-lock.yaml and install dependencies
COPY ./front/package.json ./front/pnpm-lock.yaml ./
RUN npm install -g pnpm && pnpm install --frozen-lockfile

# Copy the rest of the application source code
COPY ./front .

# Build the application; the commit shows in the About dialog.
ARG GIT_SHA=
ENV GIT_SHA=$GIT_SHA
RUN pnpm build

# 2. Production stage: Serve the built application with a lightweight web server.
FROM nginx:1.25-alpine AS prod
WORKDIR /usr/share/nginx/html

# Copy the built application from the build stage
COPY --from=build /app/dist .

# Entrypoint writes env.js, the <base href> and the nginx config (SPA fallback, APP_BASE_PATH prefix)
# from container env vars at startup, so they change without rebuilding.
COPY ./front/docker-entrypoint.sh /docker-entrypoint.sh
RUN chmod +x /docker-entrypoint.sh

# Expose port 80
EXPOSE 80

ENTRYPOINT ["/docker-entrypoint.sh"]
CMD ["nginx", "-g", "daemon off;"]
