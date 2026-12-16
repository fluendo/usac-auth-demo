#!/usr/bin/env -S sh -c 'if [ -e /.dockerenv ]; then exec sh "$0" "$@"; fi; exec docker compose --profile recorder -f "$(dirname "$0")/../docker-compose.yml" run --rm recorder "$@"'
set -eu

# Webcam + mic -> mp4, inside the compose recorder service.
# Caps come from the device: USB webcams often only do 720p30 in MJPEG.

OUT=media/recording-$(date +%Y%m%d-%H%M%S).mp4
VIDEO=/dev/video0
AUDIO=default
SIZE=1280x720
FPS=30
FORMAT=auto
LIST=

die() { echo "error: $*" >&2; exit 1; }

usage() {
    cat <<'EOF'
usage: recorder.sh [-o output.mp4] [-v /dev/videoN] [-a pulse-source|none]
                   [--size WxH] [--fps N] [--format auto|mjpeg|raw] [-l|--list]

  -o, --output FILE  mp4 path, relative to the repo (default: media/recording-<ts>.mp4)
  -v, --video DEV    capture device (default: /dev/video0)
  -a, --audio SRC    pulse source, or "none" for video only (default: default)
      --size WxH     requested frame size (default: 1280x720)
      --fps N        requested frame rate (default: 30)
      --format FMT   auto (MJPEG when the device has it, else raw)
  -l, --list         list cameras with their sizes, and audio sources
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -o|--output) OUT=$2; shift 2 ;;
        -v|--video) VIDEO=$2; shift 2 ;;
        -a|--audio) AUDIO=$2; shift 2 ;;
        --size) SIZE=$2; shift 2 ;;
        --fps) FPS=$2; shift 2 ;;
        --format) FORMAT=$2; shift 2 ;;
        -l|--list) LIST=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) usage; exit 1 ;;
    esac
done

case "$FORMAT" in auto|mjpeg|raw) ;; *) die "--format expects auto, mjpeg or raw" ;; esac
SIZE=$(printf '%s' "$SIZE" | tr 'X' 'x')
case "$SIZE" in *x*) ;; *) die "--size expects WxH, got '$SIZE'" ;; esac
W=${SIZE%x*}
H=${SIZE#*x}
case "$W:$H" in :*|*:|*[!0-9:]*) die "--size expects WxH, got '$SIZE'" ;; esac
case "$FPS" in ''|*[!0-9]*) die "--fps expects a whole number, got '$FPS'" ;; esac

# Relative paths belong to the repo; the service cwd is not the mounted tree.
case "$OUT" in /*) ;; *) OUT=/devel/$OUT ;; esac
OUT_SHOWN=${OUT#/devel/}

caps_of() {  # "MJPG 1280x720 30.000" per supported combination
    v4l2-ctl -d "$1" --list-formats-ext 2>/dev/null | awk -v q="'" '
        /^[ \t]*\[[0-9]+\]:/ { n = split($0, a, q); fmt = a[2]; size = ""; next }
        /Size: Discrete/ { size = $3; next }
        /Interval: Discrete/ {
            if (fmt != "" && size != "") {
                f = $(NF - 1); sub(/^\(/, "", f); print fmt, size, f
            }
        }'
}

is_capture() {
    v4l2-ctl -d "$1" --info 2>/dev/null |
        awk '/Device Caps/ { c = 1 } c && /Video Capture/ { ok = 1 } END { exit !ok }'
}

card_of() { v4l2-ctl -d "$1" --info 2>/dev/null | sed -n 's/.*Card type *: //p'; }

cameras() {
    for dev in /dev/video*; do
        if is_capture "$dev"; then printf '%s ' "$dev"; fi
    done
}

pulse_sources() {
    gst-device-monitor-1.0 Audio/Source 2>/dev/null |
        sed -n "s/.*pulsesrc device='\([^']*\)'.*/\1/p" | sort -u
}

have_monitor() { command -v gst-device-monitor-1.0 >/dev/null 2>&1; }

audio_ok() {
    case "$1" in default|@DEFAULT_SOURCE@) return 0 ;; esac
    have_monitor || return 0
    pulse_sources | grep -Fxq -- "$1"
}

if [ -n "$LIST" ]; then
    echo "cameras:"
    for dev in $(cameras); do
        printf '  %s  %s\n' "$dev" "$(card_of "$dev")"
        caps_of "$dev" | awk '!s[$1 " " $2]++ { printf "    %-5s %s\n", $1, $2 }'
    done
    if have_monitor; then
        echo
        echo "audio sources:"
        pulse_sources | sed 's/^/  /'
    fi
    exit 0
fi

if ! is_capture "$VIDEO"; then
    echo "error: $VIDEO is not a usable camera. Available:" >&2
    for dev in $(cameras); do printf '  %s  %s\n' "$dev" "$(card_of "$dev")" >&2; done
    exit 1
fi

if [ "$AUDIO" = none ]; then AUDIO=; fi
if [ -n "$AUDIO" ] && ! audio_ok "$AUDIO"; then
    echo "warning: pulse source '$AUDIO' not found, recording video only (see --list)" >&2
    AUDIO=
fi

# CAPS<TAB>format<TAB>size<TAB>fps-pinned
pick_caps() {
    caps_of "$VIDEO" | awk -v want="$SIZE" -v fps="$FPS" -v fmt="$FORMAT" -v q="'" '
        function closest(f,   n, a, i, s, e, p, d, best) {
            split(want, w, "x"); wp = w[1] * w[2]
            n = split(sizes[f], a, " ")
            for (i = 1; i <= n; i++) {
                s = a[i]; if (s == "") continue
                split(s, e, "x"); p = e[1] * e[2]
                d = (p > wp) ? p - wp : wp - p
                if (best == "" || d < bd) { best = s; bd = d }
            }
            return best
        }
        {
            k = $1 " " $2
            if (!(k in seen)) { seen[k] = 1; sizes[$1] = sizes[$1] " " $2 }
            hasf[k " " int($3 + .5)] = 1
        }
        END {
            split((fmt == "raw") ? "YUYV" : (fmt == "mjpeg") ? "MJPG" : "MJPG YUYV", F, " ")
            for (i = 1; i in F; i++) {
                if (!(F[i] in sizes)) continue
                s = index(" " sizes[F[i]] " ", " " want " ") ? want : closest(F[i], want)
                if (s == "") continue
                split(s, d, "x")
                c = ((F[i] == "MJPG") ? "image/jpeg" : "video/x-raw") ",width=" d[1] ",height=" d[2]
                pin = 0
                if ((F[i] " " s " " fps) in hasf) { c = c ",framerate=" fps "/1"; pin = 1 }
                if (F[i] == "MJPG") c = c " ! jpegdec"
                printf "%s\t%s\t%s\t%d\n", c, (F[i] == "MJPG" ? "mjpeg" : "raw"), s, pin
                exit
            }
            print "\t-\t-\t0"
        }'
}

VCAPS='' VFMT=- VSIZE=- VPIN=0
IFS=$(printf '\t') read -r VCAPS VFMT VSIZE VPIN <<EOF || true
$(pick_caps)
EOF

DESC=
if [ "$VFMT" = - ]; then
    echo "note: $VIDEO reports no formats, letting v4l2src negotiate" >&2
else
    DESC="$VFMT $VSIZE"
    if [ "$VPIN" = 1 ]; then
        DESC="$DESC@$FPS"
    else
        echo "note: $VIDEO has no $FPS fps at $VSIZE, using its default rate" >&2
    fi
    if [ "$VSIZE" != "$SIZE" ]; then echo "note: $VIDEO has no $SIZE, using $VSIZE" >&2; fi
fi

mkdir -p "$(dirname "$OUT")"
echo "Recording $VIDEO [$DESC]${AUDIO:+ + $AUDIO} -> $OUT_SHOWN (Ctrl+C to stop)"

# mp4mux writes the moov atom on EOS only, so stop it with SIGINT (-e), and
# provide-clock=false keeps v4l2src on the system clock instead of pulse's.
set -- gst-launch-1.0 -e v4l2src device="$VIDEO"
if [ -n "$VCAPS" ]; then
    # shellcheck disable=SC2086  # splitting the caps into words is intended
    set -- "$@" ! $VCAPS
fi
set -- "$@" ! videoconvert ! x264enc tune=zerolatency speed-preset=ultrafast ! queue ! mux.
if [ -n "$AUDIO" ]; then
    set -- "$@" pulsesrc device="$AUDIO" provide-clock=false \
        ! audio/x-raw,rate=48000,channels=2 ! audioconvert ! audioresample ! avenc_aac ! queue ! mux.
fi
set -- "$@" mp4mux name=mux ! filesink location="$OUT"

"$@" &
PID=$!
trap 'kill -INT "$PID" 2>/dev/null || true' INT TERM
STATUS=0
while kill -0 "$PID" 2>/dev/null; do wait "$PID" || STATUS=$?; done
if [ "$STATUS" -ne 0 ] && [ ! -s "$OUT" ]; then
    echo "hint: $VIDEO produced no data. Already streaming, or wrong caps? See --list." >&2
fi
exit "$STATUS"
