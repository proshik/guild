#!/bin/sh
# Run the legacy replacement through the same native installation fence as Update.
#   swap-guild.sh <new bundle> <bundle to replace> [<pid> [<folder>]]
set -eu

here=$(dirname "$0")
built="$here/../target/release/guild-desktop"
shipped="$here/../MacOS/guild-desktop"
if [ -x "$built" ]; then
    runner=$built
elif [ -x "$shipped" ]; then
    runner=$shipped
else
    runner="$2/Contents/MacOS/guild-desktop"
fi
exec "$runner" --guild-legacy-swap "$@"
