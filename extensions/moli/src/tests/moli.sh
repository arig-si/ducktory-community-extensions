#!/bin/sh
# Stands in for the Moli binary: keeps what it was run with and answers from the files beside it.
printf '%s\n' "$@" > "$0.arguments"
/usr/bin/env > "$0.environment"
cat "$0.stderr" >&2
cat "$0.stdout"
exit "$(cat "$0.status")"
