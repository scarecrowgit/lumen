#!/bin/sh
# Code 2 blocks the command, and what is printed here becomes the reason.
for word in $LUMEN_COMMAND; do
  case "$word" in
    ..* | /* | "~"*) echo "The path is outside this folder." >&2; exit 2 ;;
  esac
done
exit 0
