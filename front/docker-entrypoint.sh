#!/bin/sh
set -eu

HTML=/usr/share/nginx/html

# VITE_MENU_LINKS is JSON, so it goes in as an escaped JS string (CRs dropped, newlines folded to spaces).
MENU_LINKS=$(printf %s "${VITE_MENU_LINKS:-}" | sed -e "s/\\\\/\\\\\\\\/g" -e "s/\"/\\\\\"/g" | tr -d "\r" | tr "\n" " ")

cat > "$HTML/env.js" <<EOF
window.__ENV__ = {
    VITE_GLOBAL_DOMAIN: "${VITE_GLOBAL_DOMAIN:-}",
    VITE_USE_HTTPS: "${VITE_USE_HTTPS:-}",
    VITE_MENU_LINKS: "$MENU_LINKS"
};
EOF

# The path the app is served under (feature 41 §5.1), normalized to /…/: assets, the manifest and the
# service worker are relative, so <base href> is the only place it is written.
case "${APP_BASE_PATH:-}" in
    *[!A-Za-z0-9/_.-]*) echo "APP_BASE_PATH may only contain letters, digits, / _ . -" >&2; exit 1 ;;
esac
BASE="/${APP_BASE_PATH:-}/"
BASE=$(printf '%s' "$BASE" | sed 's#//*#/#g')
sed -i "s#<base href=\"[^\"]*\"#<base href=\"$BASE\"#" "$HTML/index.html"

# nginx serves the prefix itself, and the root too for a proxy that strips it. A share-target POST
# reaching nginx (no service worker yet) falls back to the app.
PREFIXED=""
if [ "$BASE" != "/" ]; then
    PREFIXED="
    location = ${BASE}share { return 303 ${BASE}; }
    location ^~ $BASE {
        rewrite ^${BASE}(.*)\$ /\$1 break;
        try_files \$uri /index.html;
    }"
fi
# Security headers, rationale in doc/02. Backends, S3 and map tiles are only known at runtime, hence the
# open connect/img/media; the frame is a streamed download (feature 46 §4); styles are injected inline by the UI libraries.
CSP="default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:"
CSP="$CSP; connect-src 'self' http: https:; img-src 'self' http: https: data: blob:; media-src 'self' http: https: blob:"
CSP="$CSP; worker-src 'self'; frame-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'"
cat > /etc/nginx/conf.d/default.conf <<EOF
server {
    listen 80;
    server_name _;
    root $HTML;
    index index.html;

    # Inherited by every location below only as long as none declares an add_header of its own.
    add_header Content-Security-Policy "$CSP" always;
    add_header X-Content-Type-Options "nosniff" always;
    # Origin only: share-link tokens stay out of it, and OSM tiles refuse requests without a referrer.
    add_header Referrer-Policy "strict-origin-when-cross-origin" always;
$PREFIXED
    location = /share { return 303 $BASE; }
    location / {
        try_files \$uri \$uri/ /index.html;
    }
}
EOF

exec "$@"
