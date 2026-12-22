#!/bin/sh
# Trailing spaces out, one newline at the end.
sed -i -e 's/[[:space:]]*$//' "$LUMEN_PATH"
