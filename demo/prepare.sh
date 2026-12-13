#!/usr/bin/env bash
# Builds demo/fixture from files.tsv (feature 42 §6): fetches Wikimedia Commons sources, draws the
# papers, resizes, writes capture date / GPS / camera EXIF / credits, then manifest.toml and ATTRIBUTION.md.
# Needs curl, magick, exiftool, ffmpeg (`nix develop` has them). AI-generated pictures go in own/.
set -euo pipefail
cd "$(dirname "$0")"
export LC_NUMERIC=C

for tool in curl jq magick exiftool ffmpeg; do
    command -v "$tool" >/dev/null || { echo "missing tool: $tool" >&2; exit 1; }
done

UA='ArchypixDemoFixture/1.0 (https://github.com/Archypix)'
FONT=DejaVu-Sans
OUT=fixture
mkdir -p sources/commons sources/drawn own "$OUT"
rm -f "$OUT"/*

fetch() { # $1 Commons title, $2 destination
    local name="${1#File:}" url
    name="${name// /_}"
    url="https://commons.wikimedia.org/wiki/Special:FilePath/$(printf %s "$name" | jq -sRr @uri)"
    case "$name" in *.webm|*.ogv) ;; *) url+="?width=2560" ;; esac
    for attempt in 1 2 3 4 5; do
        if curl -fsSL -A "$UA" -o "$2.part" "$url"; then mv "$2.part" "$2"; sleep 1; return; fi
        sleep $((attempt * 20))
    done
    echo "download failed: $1" >&2; exit 1
}

draw() { # $1 kind, $2 output name (seeds the content), $3 destination
    local seed n shop
    seed=$(printf %s "$2" | cksum | cut -d' ' -f1)
    n=$((10#${2//[^0-9]/} % 4))
    case "$1" in
    receipt)
        shop=("PARK STREET BAKERY" "CROIX-ROUSSE MARKET" "CENTRAL PHARMACY" "RIVERSIDE BOOKSHOP")
        magick -size 760x1180 xc:'#fbfaf5' -font "$FONT" -fill '#222' \
            -pointsize 40 -annotate +80+110 "${shop[$n]}" \
            -pointsize 26 -annotate +80+170 "12 Lilac Street, 69004 Lyon" \
            -annotate +80+260 "Receipt No. $((seed % 9000 + 1000))" \
            -annotate +80+360 "Item A .............. €$((seed % 9 + 2)).40" \
            -annotate +80+410 "Item B .............. €$((seed % 5 + 1)).90" \
            -annotate +80+460 "Item C .............. €$((seed % 7 + 3)).15" \
            -pointsize 34 -annotate +80+580 "TOTAL ......... €$((seed % 20 + 12)).45" \
            -pointsize 24 -annotate +80+700 "CARD **** $((seed % 9000 + 1000))   THANK YOU!" \
            \( +clone -background '#0006' -shadow 60x14+10+14 \) +swap -background none -layers merge +repage \
            -rotate $((seed % 7 - 3)) -background '#7a6a58' -gravity center -extent 1100x1500 "$3"
        ;;
    document)
        local args=() y=330 i
        for i in $(seq 1 22); do args+=(-annotate "+150+$y" "$i. The tenant agrees to the terms and conditions set out above."); y=$((y + 52)); done
        magick -size 1240x1754 xc:white -font "$FONT" -fill '#111' \
            -pointsize 46 -annotate +150+180 "TENANCY AGREEMENT" \
            -pointsize 26 -annotate +150+250 "Property — 4 Linden Square, 69004 Lyon" \
            -pointsize 24 "${args[@]}" \
            -pointsize 26 -annotate +150+1580 "Signature:" \
            -background '#8b8378' -gravity center -extent 1440x1960 -rotate 2 "$3"
        ;;
    screenshot)
        local titles=("Weather" "Messages" "Calendar" "Bank")
        magick -size 1170x2532 xc:'#f2f2f7' -font "$FONT" \
            -fill '#000' -pointsize 44 -annotate +60+90 "09:$((seed % 50 + 10))" \
            -pointsize 84 -annotate +60+300 "${titles[$n]}" \
            -fill white -draw "roundrectangle 40,380 1130,820 40,40" \
            -draw "roundrectangle 40,860 1130,1300 40,40" \
            -draw "roundrectangle 40,1340 1130,1780 40,40" \
            -fill '#3a3a3c' -pointsize 48 \
            -annotate +100+500 "Lyon — $((seed % 15 + 8))°C" -annotate +100+980 "Reminder: appointment at $((seed % 3 + 9)) am" \
            -annotate +100+1460 "Balance: €$((seed % 900 + 100)).00" \
            -fill '#007aff' -draw "roundrectangle 335,2380 835,2420 20,20" "$3"
        ;;
    esac
}

# files.tsv `camera`: a body, or `body:lens` for the main user's phones (exif column: the shot's values).
declare -A CAMERAS=(
    [sony-a6700]="Make=SONY;Model=ILCE-6700"
    [nikon-z6ii]="Make=NIKON CORPORATION;Model=NIKON Z 6_2"
    [nikon-d750]="Make=NIKON CORPORATION;Model=NIKON D750"
    [nikon-d3300]="Make=NIKON CORPORATION;Model=NIKON D3300"
    [nikon-d3500]="Make=NIKON CORPORATION;Model=NIKON D3500"
    [canon-5d4]="Make=Canon;Model=Canon EOS 5D Mark IV"
    [canon-60d]="Make=Canon;Model=Canon EOS 60D"
    [iphone-xs]="Make=Apple;Model=iPhone XS;LensMake=Apple;WhiteBalance#=0"
    [iphone-xs:wide]="LensModel=iPhone XS back dual camera 4.25mm f/1.8;FNumber=1.8;FocalLength=4.25;FocalLengthIn35mmFormat=26"
    [iphone-xs:tele]="LensModel=iPhone XS back dual camera 6mm f/2.4;FNumber=2.4;FocalLength=6;FocalLengthIn35mmFormat=52"
    [iphone-xs:front]="LensModel=iPhone XS front TrueDepth camera 2.87mm f/2.2;FNumber=2.2;FocalLength=2.87;FocalLengthIn35mmFormat=32"
    [iphone-13]="Make=Apple;Model=iPhone 13;LensMake=Apple;WhiteBalance#=0"
    [iphone-13:wide]="LensModel=iPhone 13 back dual wide camera 5.1mm f/1.6;FNumber=1.6;FocalLength=5.1;FocalLengthIn35mmFormat=26"
    [iphone-13:ultra]="LensModel=iPhone 13 back dual wide camera 1.54mm f/2.4;FNumber=2.4;FocalLength=1.54;FocalLengthIn35mmFormat=14"
    [iphone-13:front]="LensModel=iPhone 13 front camera 2.71mm f/2.2;FNumber=2.2;FocalLength=2.71;FocalLengthIn35mmFormat=23"
    [iphone-15-pro]="Make=Apple;Model=iPhone 15 Pro;LensMake=Apple;WhiteBalance#=0"
    [iphone-15-pro:wide]="LensModel=iPhone 15 Pro back triple camera 6.765mm f/1.78;FNumber=1.78;FocalLength=6.765;FocalLengthIn35mmFormat=24"
    [iphone-15-pro:tele]="LensModel=iPhone 15 Pro back triple camera 9mm f/2.8;FNumber=2.8;FocalLength=9;FocalLengthIn35mmFormat=77"
    [iphone-15-pro:ultra]="LensModel=iPhone 15 Pro back triple camera 2.22mm f/2.2;FNumber=2.2;FocalLength=2.22;FocalLengthIn35mmFormat=13"
    [iphone-15-pro:front]="LensModel=iPhone 15 Pro front camera 2.69mm f/1.9;FNumber=1.9;FocalLength=2.69;FocalLengthIn35mmFormat=23"
)

exif_args() { # $1 camera, $2 exif column → `-Tag=value` lines
    local pairs="" p
    if [ -n "$1" ]; then
        [ -n "${CAMERAS[${1%%:*}]:-}" ] || { echo "unknown camera: $1" >&2; exit 1; }
        pairs="${CAMERAS[${1%%:*}]}"
        if [[ $1 == *:* ]]; then
            [ -n "${CAMERAS[$1]:-}" ] || { echo "unknown camera: $1" >&2; exit 1; }
            pairs+=";${CAMERAS[$1]}"
        fi
    fi
    pairs+=";$2"
    IFS=';' read -ra p <<< "$pairs"
    for p in "${p[@]}"; do [ -n "$p" ] && printf -- '-%s\n' "$p"; done
}

missing=()
files_toml=""
attribution=""
while IFS=$'\037' read -r file source author licence taken offset lat lon alt owner tags camera exif; do
    [ "$file" = file ] && continue
    case "$source" in
    File:*)
        ext="${source##*.}"
        src="sources/commons/${file%.*}.${ext,,}"
        [ -f "$src" ] || fetch "$source" "$src"
        url="https://commons.wikimedia.org/wiki/${source// /_}"
        ;;
    own:*)
        src="own/${source#own:}"
        url=""
        [ -f "$src" ] || { missing+=("$src"); continue; }
        ;;
    draw:*)
        src="sources/drawn/${file%.*}.png"
        draw "${source#draw:}" "$file" "$src"
        url=""
        ;;
    esac

    dst="$OUT/$file"
    case "$file" in
    *.mp4)
        iso="${taken:0:4}-${taken:5:2}-${taken:8:2}T${taken:11}Z"
        ffmpeg -nostdin -loglevel error -y -ss 2 -t 5 -i "$src" -vf scale=-2:720 -an -c:v libx264 -crf 28 \
            -pix_fmt yuv420p -movflags +faststart -map_metadata -1 -metadata creation_time="$iso" \
            -metadata location="$(printf '%+08.4f%+09.4f/' "$lat" "$lon")" "$dst"
        ;;
    *)
        q=80; [[ $file == *.heic ]] && q=55
        magick "$src" -auto-orient -resize '1600x1600>' -strip -quality $q "$dst"
        gps=()
        [ -n "$lat" ] && gps=(-GPSLatitude="$lat" -GPSLatitudeRef="$lat" -GPSLongitude="$lon" -GPSLongitudeRef="$lon")
        [ -n "$alt" ] && gps+=(-GPSAltitude="$alt" -GPSAltitudeRef#=0)
        args=$(exif_args "$camera" "$exif")
        cam=(); [ -n "$args" ] && mapfile -t cam <<< "$args"
        exiftool -q -overwrite_original -DateTimeOriginal="$taken" -CreateDate="$taken" \
            -OffsetTimeOriginal="$offset" -OffsetTimeDigitized="$offset" -OffsetTime="$offset" "${gps[@]}" "${cam[@]}" \
            -Artist="$author" -Copyright="$author, $licence${url:+ — $url}" "$dst"
        ;;
    esac

    credit="$author · $licence"
    files_toml+=$'\n'"[files.\"$file\"]"$'\n'
    [ "$owner" != main ] && files_toml+="owner = \"$owner\""$'\n'
    [ -n "$tags" ] && files_toml+="tags = [\"${tags//,/\", \"}\"]"$'\n'
    files_toml+="credit = \"$credit\""$'\n'
    [ -n "$url" ] && files_toml+="source = \"$url\""$'\n'
    attribution+="| \`$file\` | $author | $licence | ${url:+[Wikimedia Commons]($url)} |"$'\n'
done < <(tr '\t' '\037' < files.tsv)  # \037: empty fields must not collapse like tabs do

{ cat manifest.base.toml; printf %s "$files_toml"; } > "$OUT/manifest.toml"
cat > "$OUT/ATTRIBUTION.md" <<EOF
# Demo fixture credits

Generated by \`demo/prepare.sh\` from \`demo/files.tsv\`. Every picture was resized and its
metadata rewritten (synthetic capture date and location; the original's camera EXIF, else synthesized phone EXIF; credit in
\`Artist\` / \`Copyright\`).
Licences: [CC0](https://creativecommons.org/publicdomain/zero/1.0/),
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/),
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) — a modified CC BY-SA picture stays
under CC BY-SA 4.0. AI-generated pictures show fictional people.

| File | Author | Licence | Source |
|:-----|:-------|:--------|:-------|
$attribution
EOF

if [ ${#missing[@]} -gt 0 ]; then
    printf 'missing own sources (left out of the fixture):\n' >&2
    printf '  %s\n' "${missing[@]}" >&2
    exit 2
fi
