#!/bin/sh
if grep -rliE "drop (table|column)" migrations 2>/dev/null; then
  echo "A migration drops data." >&2
  exit 2
fi
exit 0
