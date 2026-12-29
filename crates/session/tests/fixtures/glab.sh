#!/bin/sh
dir="$(dirname "$0")"
[ "$GLAB_NO_PROMPT" = true ] || { echo "would prompt" >&2; exit 3; }
trap 'echo term >> "$dir/signals.log"; exit 143' TERM
endpoint=""
prev=""
for arg in "$@"; do
  case "$prev" in
    --hostname) prev=""; continue ;;
  esac
  case "$arg" in
    api|--include) ;;
    --hostname) prev="$arg" ;;
    *) [ -z "$endpoint" ] && endpoint="$arg" ;;
  esac
done
printf '%s\n' "$*" >> "$dir/calls.log"
for name in $ENV_SEEN; do eval "printf '%s=%s\n' \"\$name\" \"\${$name-<unset>}\"" >> "$dir/env.log"; done
mkdir "$dir/running/$$" 2>/dev/null
n=$(ls "$dir/running" | wc -l | tr -d ' ')
echo "$n" >> "$dir/concurrency.log"
name="$(printf '%s' "$endpoint" | tr '/?&=:%' '______')"
# The whole group deaf to SIGTERM: only a SIGKILL ends it.
if [ -f "$dir/fixtures/$name.deaf" ]; then trap '' TERM; fi
if [ -f "$dir/fixtures/$name.sleep" ]; then
  # A foreground sleep can defer the shell's TERM trap when the signal
  # races its launch. The wait builtin is interruptible.
  sleep "$(cat "$dir/fixtures/$name.sleep")" &
  wait "$!"
fi
echo "$endpoint" >> "$dir/finished.log"
rmdir "$dir/running/$$"
# What glab prints with --include: the status line and headers, then the body.
if [ -f "$dir/fixtures/$name.raw" ]; then
  cat "$dir/fixtures/$name.raw"
  [ -f "$dir/fixtures/$name.stderr" ] || exit 0
fi
if [ -f "$dir/fixtures/$name.stderr" ]; then
  cat "$dir/fixtures/$name.stderr" >&2
  exit "$(cat "$dir/fixtures/$name.exit" 2>/dev/null || echo 1)"
fi
if [ -f "$dir/fixtures/$name.flood" ]; then
  yes xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx >&"$(cat "$dir/fixtures/$name.flood")"
fi
if [ -f "$dir/fixtures/$name.json" ]; then cat "$dir/fixtures/$name.json"; exit 0; fi
echo "glab: 404 Not Found (HTTP 404)" >&2
exit 1
