# Larviterm: marca prompts y comandos (OSC 133) para dibujar bloques.
[[ -n "$_LARVITERM_LOADED" ]] && return
typeset -g _LARVITERM_LOADED=1
typeset -gi _larviterm_running=0
typeset -g _larviterm_a=$'%{\e]133;A\a%}'
typeset -g _larviterm_b=$'%{\e]133;B\a%}'

autoload -Uz add-zsh-hook

# Añade a `claude` la línea de estado con la que Larviterm conoce tus límites.
# Solo en esta terminal y solo si nada más la define.
_larviterm_hook_claude() {
  [[ -r "$LARVITERM_CLAUDE_SETTINGS" ]] || return
  (( $+commands[claude] && ! $+functions[claude] )) || return
  functions[claude]='
    local -a extra
    # Sin argumentos, con opciones o con una petición: no en subcomandos.
    if [[ -r "$LARVITERM_CLAUDE_SETTINGS" && ( $# -eq 0 || "$1" == -* || "$1" == *" "* ) ]] &&
       (( ! ${@[(I)--settings*]} )) &&
       ! command grep -qs "\"statusLine\"" .claude/settings.json .claude/settings.local.json; then
      extra=(--settings "$LARVITERM_CLAUDE_SETTINGS")
    fi
    command claude "${extra[@]}" "$@"'
}

# Envuelve PS1. Devuelve 0 solo si tuvo que cambiarlo.
_larviterm_wrap_prompt() {
  [[ "$PS1" == *$'\e]133;A'* ]] && return 1
  PS1="${_larviterm_a}${PS1}${_larviterm_b}"
  return 0
}

_larviterm_precmd() {
  local -i ret=$?
  # Se registra aquí y no al cargar: los plugins de .zshrc (oh-my-zsh, p. ej.)
  # redefinen zle-line-init, y hay que engancharse después de ellos.
  if [[ -z "$_larviterm_zle" ]]; then
    typeset -g _larviterm_zle=1
    autoload -Uz add-zle-hook-widget
    add-zle-hook-widget line-init _larviterm_line_init
    _larviterm_hook_claude
  fi
  if (( _larviterm_running )); then
    builtin print -n "\e]133;D;${ret}\a"
    _larviterm_running=0
  else
    builtin print -n "\e]133;D\a"
  fi
  builtin print -n "\e]7;file://${HOST}${PWD//\%/%25}\a"
  # Los temas (oh-my-posh, starship…) reescriben PS1 en su propio precmd:
  # hay que ejecutarse siempre al final de la lista.
  if [[ "${precmd_functions[-1]}" != _larviterm_precmd ]]; then
    precmd_functions=(${precmd_functions:#_larviterm_precmd} _larviterm_precmd)
  fi
  _larviterm_wrap_prompt
  return 0
}

# Cubre el primer prompt y los temas que cambian PS1 después de precmd.
_larviterm_line_init() {
  _larviterm_wrap_prompt && zle .reset-prompt
  return 0
}

_larviterm_preexec() {
  emulate -L zsh
  setopt no_multibyte
  local LC_ALL=C cmd="${1[1,2048]}" hex='' h c
  local -i i
  for (( i = 1; i <= $#cmd; i++ )); do
    c="$cmd[i]"
    builtin printf -v h '%02x' $(( #c ))
    hex+="$h"
  done
  _larviterm_running=1
  builtin print -n "\e]6973;cmd;${hex}\a\e]133;C\a"
}

add-zsh-hook precmd _larviterm_precmd
add-zsh-hook preexec _larviterm_preexec
