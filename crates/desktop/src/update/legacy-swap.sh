set -eu

staged=$1
app=$2
pid=${3:-}
folder=${4:-}

if [ -n "$folder" ]; then
    case "$folder" in
        /?*)
            if [ "$(dirname "$staged")" = "$folder" ] && [ ! -L "$folder" ]; then
                trap 'rm -rf "$folder"' EXIT
            else
                echo "swap-guild: $folder does not hold $staged; it is kept" >&2
            fi
            ;;
        *)
            echo "swap-guild: $folder is not an absolute folder; it is kept" >&2
            ;;
    esac
fi

reopen() {
    if [ -n "${GUILD_STATE_DIR:-}" ]; then
        /usr/bin/open -n --env "GUILD_STATE_DIR=$GUILD_STATE_DIR" "$1"
    else
        /usr/bin/open -n "$1"
    fi
}

if [ -n "$pid" ]; then
    trap '' HUP
    remaining=60
    while kill -0 "$pid" 2>/dev/null; do
        if [ "$remaining" -eq 0 ]; then
            echo "swap-guild: the Desktop did not exit" >&2
            exit 1
        fi
        sleep 1
        remaining=$((remaining - 1))
    done
fi

old="$app.old"
if [ -e "$old" ] || [ -L "$old" ]; then
    echo "swap-guild: an existing backup was kept; no replacement attempted" >&2
    exit 1
fi
if [ -d "$app" ]; then
    /bin/mv "$app" "$old"
fi
if ! /usr/bin/ditto "$staged" "$app"; then
    rm -rf "$app"
    if [ -d "$old" ]; then
        /bin/mv "$old" "$app"
    fi
    echo "swap-guild: the copy failed; the previous bundle was kept" >&2
    if [ -n "$pid" ] && [ -d "$app" ]; then
        reopen "$app"
    fi
    exit 1
fi
rm -rf "$old" "$staged"
# Preserve the staged timestamp for reproducible bundles.
if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
    touch "$app"
fi
echo "swap-guild: $app replaced"

if [ -n "$pid" ]; then
    reopen "$app"
fi
