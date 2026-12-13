#!/usr/bin/env bash
# Generates the demo's AI people pictures (feature 42 §6) with Google's image model into demo/own/,
# through Replicate (default) or the Gemini API directly. One reference portrait per person
# (demo/sources/people-refs/), then every scene from it. Existing files are skipped: delete a bad
# picture and re-run to redo only that one.
#   REPLICATE_API_TOKEN=… ONLY=alice ./generate-people.sh     # one person (try this first)
#   REPLICATE_API_TOKEN=… ./generate-people.sh                # the rest
#   PROVIDER=gemini GEMINI_API_KEY=… ./generate-people.sh
set -euo pipefail
cd "$(dirname "$0")"

for tool in curl jq magick; do
    command -v "$tool" >/dev/null || { echo "missing tool: $tool" >&2; exit 1; }
done
PROVIDER="${PROVIDER:-replicate}"
case "$PROVIDER" in
replicate) : "${REPLICATE_API_TOKEN:?set REPLICATE_API_TOKEN}"; MODEL="${MODEL:-google/nano-banana}" ;;
gemini) : "${GEMINI_API_KEY:?set GEMINI_API_KEY}"; MODEL="${MODEL:-gemini-2.5-flash-image}" ;;
*) echo "PROVIDER must be replicate or gemini" >&2; exit 1 ;;
esac
# Seconds between requests: Replicate throttles accounts with little credit.
PAUSE="${PAUSE:-10}"
REFS=sources/people-refs
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
mkdir -p own "$REFS"

declare -A CAST=(
    [alice]="a woman in her early 30s, shoulder-length curly auburn hair, freckles, green eyes, round glasses"
    [ben]="a man in his late 30s, short black hair, trimmed beard, brown skin, broad smile"
    [chloe]="a woman in her mid 20s, long straight black hair, East Asian, small silver earrings"
    [david]="a man around 60, grey hair, clean-shaven, blue eyes, light wrinkles"
    [emma]="a girl about 8 years old, blond hair in two braids, gap-toothed smile"
)

STYLE="Photorealistic smartphone photo, natural light, everyday setting in Lyon, France. Faces clearly visible, not hidden by sunglasses. No text, no watermark, no logos."

# person|NN|other people in the picture|scene. 01 is the anchor: one face, frontal.
SCENES=$(cat <<'EOF'
alice|01||portrait at a window, looking at the camera
alice|02||reading a book in a park in summer
alice|03|ben|laughing together at a dinner table
alice|04||hiking selfie on a hill
alice|05|chloe|birthday party with balloons
alice|06||walking a dog in a street
alice|07||under an umbrella in the rain
alice|08||at a desk with a laptop, evening lamp
ben|01||portrait on a balcony, looking at the camera
ben|02||cooking pasta in a kitchen
ben|03||playing guitar at home
ben|04||cheering at a football match in the stands
ben|05|david|barbecue in a garden
ben|06|emma|carrying the girl on his shoulders in a park
ben|07||running in a park in sportswear
ben|08||selfie in a crowded tram
chloe|01||portrait in a café, looking at the camera
chloe|02||cycling along a river quay
chloe|03||at a street market with a tote bag
chloe|04||studying at a library table
chloe|05||ice skating in a winter coat
chloe|06|alice,ben|picnic on the grass in a park
chloe|07||painting a wall in a new flat
chloe|08||at a concert under colored lights
david|01||portrait in a garden, looking at the camera
david|02||reading a newspaper on a bench
david|03||gardening, picking tomatoes
david|04|emma|grandfather and granddaughter building a toy brick house on the floor
david|05||playing chess in a park
david|06|alice|Christmas dinner at a table
david|07||fishing on a riverbank
david|08|ben|wedding guests in suits outside a town hall
emma|01||portrait on a sofa, looking at the camera
emma|02||blowing out birthday candles on a cake
emma|03||on a swing, autumn leaves
emma|04||drawing with crayons at a table
emma|05||playing in the snow, winter hat, face visible
emma|06||first day of school with a backpack
emma|07||at a playground eating an ice cream
emma|08||holding a cat
EOF
)

# Each provider sends one request and writes the picture to $TMP/img. Returns 0 on success, 1 to
# retry, 2 on a fatal error (after printing why).
# $1 prompt, $2 aspect ratio, $3… reference images (in prompt order)
request_gemini() {
    local prompt="$1" aspect="$2" parts="$TMP/parts.json" i=0 code data
    shift 2
    jq -n --arg t "$prompt" '[{text: $t}]' > "$parts"
    for ref in "$@"; do
        base64 < "$ref" | tr -d '\n' > "$TMP/ref$i"
        jq --rawfile d "$TMP/ref$i" '. + [{inline_data: {mime_type: "image/png", data: $d}}]' "$parts" > "$TMP/p" && mv "$TMP/p" "$parts"
        i=$((i + 1))
    done
    jq -n --slurpfile parts "$parts" --arg ar "$aspect" \
        '{contents: [{parts: $parts[0]}], generationConfig: {responseModalities: ["IMAGE"], imageConfig: {aspectRatio: $ar}}}' > "$TMP/req.json"
    code=$(curl -sS -o "$TMP/res.json" -w '%{http_code}' -H "x-goog-api-key: $GEMINI_API_KEY" \
        -H 'Content-Type: application/json' --data-binary @"$TMP/req.json" \
        "https://generativelanguage.googleapis.com/v1beta/models/$MODEL:generateContent")
    case "$code" in
    200)
        data=$(jq -r '[.candidates[0].content.parts[]? | (.inlineData // .inline_data) | select(.) | .data][0] // empty' "$TMP/res.json")
        [ -n "$data" ] && { printf %s "$data" | base64 -d > "$TMP/img"; return 0; }
        echo "no image: $(jq -c '.candidates[0].finishReason, [.candidates[0].content.parts[]?.text]' "$TMP/res.json")" >&2
        return 1 ;;
    429 | 5*) echo "HTTP $code" >&2; return 1 ;;
    *) echo "HTTP $code: $(jq -r '.error.message // .' "$TMP/res.json")" >&2; return 2 ;;
    esac
}

request_replicate() {
    local prompt="$1" aspect="$2" uris="$TMP/uris.json" i=0 code status url
    shift 2
    echo '[]' > "$uris"
    for ref in "$@"; do
        # A small JPEG data URI: Replicate takes data URIs only for small files.
        magick "$ref" -resize '768x768>' -quality 85 "$TMP/ref$i.jpg"
        { printf 'data:image/jpeg;base64,'; base64 < "$TMP/ref$i.jpg" | tr -d '\n'; } > "$TMP/ref$i"
        jq --rawfile d "$TMP/ref$i" '. + [$d]' "$uris" > "$TMP/u" && mv "$TMP/u" "$uris"
        i=$((i + 1))
    done
    jq -n --arg p "$prompt" --arg ar "$aspect" --slurpfile u "$uris" \
        '{input: ({prompt: $p, aspect_ratio: $ar, output_format: "jpg"} + (if ($u[0] | length) > 0 then {image_input: $u[0]} else {} end))}' > "$TMP/req.json"
    code=$(curl -sS -o "$TMP/res.json" -w '%{http_code}' -H "Authorization: Bearer $REPLICATE_API_TOKEN" \
        -H 'Content-Type: application/json' -H 'Prefer: wait' --data-binary @"$TMP/req.json" \
        "https://api.replicate.com/v1/models/$MODEL/predictions")
    case "$code" in
    200 | 201 | 202) ;;
    429 | 5*) echo "HTTP $code" >&2; return 1 ;;
    *) echo "HTTP $code: $(jq -r '.detail // .' "$TMP/res.json")" >&2; return 2 ;;
    esac
    # `Prefer: wait` holds up to a minute; past that, poll the prediction.
    while status=$(jq -r .status "$TMP/res.json"); [ "$status" = starting ] || [ "$status" = processing ]; do
        sleep 3
        curl -sS -o "$TMP/res.json" -H "Authorization: Bearer $REPLICATE_API_TOKEN" "$(jq -r .urls.get "$TMP/res.json")"
    done
    if [ "$status" != succeeded ]; then
        echo "prediction $status: $(jq -r '.error // empty' "$TMP/res.json")" >&2
        return 1
    fi
    url=$(jq -r 'if (.output | type) == "array" then .output[0] else .output end' "$TMP/res.json")
    curl -sSf -o "$TMP/img" "$url" || return 1
}

# $1 prompt, $2 aspect ratio, $3 output file, $4… reference images (in prompt order)
generate() {
    local prompt="$1" aspect="$2" out="$3" rc
    shift 3
    for attempt in 1 2 3 4 5; do
        rc=0
        "request_$PROVIDER" "$prompt" "$aspect" "$@" || rc=$?
        if [ "$rc" = 0 ]; then
            magick "$TMP/img" -quality 92 "$out"
            echo "ok    $out" >&2
            sleep "$PAUSE"
            return
        fi
        [ "$rc" = 2 ] && { echo "failed $out" >&2; exit 1; }
        echo "retry $out" >&2
        sleep $((attempt * 15))
    done
    echo "giving up on $out" >&2
    exit 1
}

reference() { # $1 person → path of their reference portrait, generated once
    local ref="$REFS/$1.png"
    [ -f "$ref" ] || generate "Photorealistic head-and-shoulders portrait of ${CAST[$1]}, neutral background, soft daylight, looking at the camera." "3:4" "$ref"
    echo "$ref"
}

while IFS='|' read -r who nn with scene; do
    [ -n "${ONLY:-}" ] && [ "$who" != "$ONLY" ] && continue
    out="own/people-$who-$nn.jpg"
    [ -f "$out" ] && continue
    people=("$who")
    [ -n "$with" ] && IFS=',' read -ra more <<< "$with" && people+=("${more[@]}")
    refs=() intro=""
    for i in "${!people[@]}"; do
        refs+=("$(reference "${people[$i]}")")
        intro+="Image $((i + 1)) shows ${CAST[${people[$i]}]}. "
    done
    case ${#people[@]} in 1) aspect=3:4 ;; 2) aspect=4:3 ;; *) aspect=16:9 ;; esac
    if [ ${#people[@]} -eq 1 ]; then
        prompt="${intro}Make a new photo of this same person, same face: $scene. Only this person in the frame. $STYLE"
    else
        prompt="${intro}Make a new photo of these same people together, same faces, each one recognizable: $scene. $STYLE"
    fi
    generate "$prompt" "$aspect" "$out" "${refs[@]}"
done <<< "$SCENES"
