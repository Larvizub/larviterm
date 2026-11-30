# Larviterm: arranque de la integración con zsh.
#
# La app apunta ZDOTDIR a esta carpeta. Lo primero es devolver ZDOTDIR a su
# valor original para que zsh siga leyendo tus propios archivos.
if [[ -n "${LARVITERM_ORIG_ZDOTDIR+x}" ]]; then
  export ZDOTDIR="$LARVITERM_ORIG_ZDOTDIR"
  unset LARVITERM_ORIG_ZDOTDIR
else
  unset ZDOTDIR
fi

() {
  local user_env="${ZDOTDIR-$HOME}/.zshenv"
  [[ -r "$user_env" ]] && builtin source -- "$user_env"
}

if [[ -o interactive && -n "$LARVITERM_SHELL_DIR" && -r "$LARVITERM_SHELL_DIR/zsh/integration.zsh" ]]; then
  builtin source -- "$LARVITERM_SHELL_DIR/zsh/integration.zsh"
fi
