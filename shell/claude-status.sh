#!/bin/sh
# Larviterm: guarda el uso que Claude Code entrega a su línea de estado.
umask 077
dir=$(dirname "$0")
input=$(cat)
file="$dir/claude-${LARVITERM_PANE:-0}.json"
printf '%s' "$input" > "$file.$$" && mv -f "$file.$$" "$file"
# La línea de estado que ya tuvieras se sigue mostrando.
if [ -f "$dir/original.sh" ]; then
  printf '%s' "$input" | /bin/sh "$dir/original.sh"
fi
exit 0
