# Larviterm

Terminal nativa para macOS y Windows escrita en Rust. Interfaz dibujada por GPU
(Metal o DirectX, con [GPUI](https://www.gpui.rs)), emulación VT de
[alacritty_terminal](https://crates.io/crates/alacritty_terminal), espacios de
trabajo divisibles y detección de agentes de IA con estadísticas de uso.

De los agentes se guardan metadatos (tokens, modelo, proyecto, hora) y, si usas el
historial de sesiones, un índice privado con el texto de tus conversaciones para
poder buscarlas; se puede desactivar. Nada de eso sale de tu equipo. La app solo usa la
red a través de `git` y `gh` (al subir, traer o consultar GitHub), de tu agente si
pulsas «Redactar» o «Revisar» o usas el Modo Manual y para buscar actualizaciones en
GitHub, sin enviar nada tuyo (se desactiva en Configuración → Acerca de).

## Instalar

```sh
brew install rustup && rustup default stable   # si aún no tienes Rust
./scripts/bundle.sh                            # crea dist/Larviterm.app
cp -R dist/Larviterm.app /Applications/
```

No hace falta Xcode completo, basta con las Command Line Tools: los shaders se
compilan al arrancar. La firma es ad-hoc, válida en la máquina donde se compila;
para distribuir la app hay que firmarla con un Developer ID y notarizarla.

### Windows (en pruebas)

Descarga `Larviterm-<versión>-windows-x64-setup.exe` de
[Releases](https://github.com/Larvizub/larviterm/releases) y ábrelo: se instala
para tu usuario, sin pedir permisos de administrador, y deja Larviterm en el menú
Inicio (y en el Escritorio, si lo eliges). Se desinstala desde Configuración →
Aplicaciones; tu configuración y tus datos se conservan. Necesita Windows 10 (1809)
o posterior, de 64 bits.

El instalador no está firmado, así que SmartScreen avisará la primera vez («Más
información» → «Ejecutar de todas formas»).

También hay un `.zip` portátil: se descomprime entero y se abre `Larviterm.exe`,
dejando `conpty.dll` y `OpenConsole.exe` a su lado (son la consola de Windows
Terminal, más nueva que la del sistema).

Para compilarla: Rust (`rustup`), Visual Studio Build Tools con el SDK de Windows
(trae `fxc.exe`, que compila los shaders) y `cargo build --release`. La compilación
para Windows y el instalador (Inno Setup, `installer/larviterm.iss`) están en
`.github/workflows/windows.yml`.

En Windows:

- El shell por defecto es PowerShell 7 (`pwsh`), o Windows PowerShell si no está;
  se cambia en `terminal.shell`. Los bloques de comandos funcionan con las dos.
- Los atajos siguen a Windows Terminal: Ctrl pertenece al programa del panel, y
  los de la app usan Ctrl+Mayús o Alt (Ctrl+Mayús+P, Ctrl+Mayús+D, Alt+flechas…).
  Ninguno usa Ctrl+Alt, que en teclados en español es AltGr. La lista completa
  está en Configuración → Atajos.
- No hay barra de menús: todo está en la paleta de comandos.
- Los datos van en `%APPDATA%\Larviterm` y la configuración en
  `%USERPROFILE%\.config\larviterm\config.toml`.

## Qué hace

**Proyectos → pestañas → paneles.** La barra lateral lista Raíz y los proyectos; cada
uno tiene sus pestañas, y cada pestaña se divide en paneles. Las pestañas cambian de
orden arrastrándolas: la que sueltas sobre otra ocupa su sitio. Los divisores se arrastran
(doble clic los iguala) y hay disposiciones listas: columnas, filas, cuadrícula
2×2 y principal con pila. La sesión se restaura al abrir.

**Raíz.** Una terminal convencional, en tu carpeta personal, para lo que no es de
ningún proyecto. Está siempre arriba: un clic o ⌘1 lleva a ella, y ⌘N abre ahí una
terminal nueva desde cualquier sitio.

**Proyectos.** Cada carpeta que añades es su propio espacio, con pestañas
independientes. Un clic lleva a él tal como lo dejaste, o lo crea; ⌘T abre las
pestañas en su carpeta. La fila muestra su rama, cuántas pestañas tiene y sus
agentes. Con clic derecho se divide, se abre con un agente o se ven sus sesiones.
Se añaden con +, arrastrando desde Finder o con la carpeta actual, y se reordenan
arrastrando. «Repartir pestañas en sus proyectos» (⌘P) lleva a su sitio las que
tengas en Raíz. Quitar un proyecto no toca la carpeta ni cierra sus pestañas, que
pasan a Raíz.

**Bloques de comandos.** Cada comando y su salida forman un bloque con su
resultado y duración; los fallidos se marcan en rojo. Al pasar el ratón se puede
copiar el comando, copiar la salida o repetirlo. Necesita zsh (la integración se
carga sola, sin tocar tu `.zshrc`) o fish 4+.

**Comandos guardados.** El clic derecho en la terminal abre un menú con más de 200
comandos de uso común por categorías (Git, archivos, procesos, red, SSH, Docker,
Node.js, npm, pnpm, Firebase, Homebrew, macOS…) y los tuyos; ⌥⌘P los busca todos. Un clic lo escribe sin
ejecutarlo y ▶ (o ⌘ clic) lo ejecuta; con un programa en marcha nunca pulsa Enter.
«Guardar este comando…» toma el del bloque bajo el ratón o la selección. En
Configuración → Comandos se crean, editan, ocultan y personalizan; se guardan en
`~/.config/larviterm/commands.toml`:

```toml
[[command]]
name = "Desplegar"
command = "make deploy ENV={{entorno=pruebas}}"   # se pregunta al usarlo
category = "Trabajo"
run = true                                        # se ejecuta al elegirlo
```

Las categorías de programas que no tienes instalados no salen en el menú. Si un
programa captura el ratón, ⇧ clic derecho abre el menú.

**Pestañas nuevas (+).** El + de las pestañas abre un menú: una terminal (⌘T),
una que arranca con cualquiera de tus agentes instalados o el Modo Manual.

**Modo Manual.** Una pestaña para pedirle algo a Claude Code sin que escriba nada por
su cuenta. Eliges el modelo arriba (los que ofrece tu cuenta) y escribes lo que
necesitas (↩ envía, ⇧↩ salta de línea). El modelo no responde con explicaciones,
planes ni resúmenes, que gastarían tokens: solo propone los cambios, y su porqué se ve
en el código. Los archivos que quiere crear o modificar quedan arriba, «por revisar».
Entras en cada uno, ves el diff y lo apruebas o lo rechazas con un motivo opcional, que
le llega al modelo; solo entonces se escribe. Si le falta algo para hacer los cambios,
la pregunta aparece con sus opciones (o «Otra respuesta») y se contesta ahí mismo. Su
texto solo se muestra si un turno acaba sin cambios ni preguntas, para saber por qué.
La pestaña se marca en ámbar mientras espera, también en la barra lateral y el Dock.

Solo puede leer, buscar y proponer cambios en la carpeta de la pestaña: no tiene
terminal ni red. Corre como `claude --restricted`, así que tu configuración (modo de
permisos, reglas, hooks) no puede aprobar nada por ti; si algo se escribiera sin pasar
por la app, lo avisa. «Detener» corta el turno y «Reanudar» sigue la conversación si
Claude Code se cerró. Al reabrir la app, la pestaña vuelve con su carpeta y su modelo,
sin la conversación (que sigue en el historial de sesiones de Claude Code).

**Agentes de IA.** Reconoce por su proceso Claude Code, Codex, OpenCode, Gemini
CLI, Cursor Agent, Copilot CLI, Aider, Amp, Crush, Droid, Qwen Code, Kiro y Kimi
Code.
Muestra si trabajan, esperan o te necesitan, su CPU y memoria, y avisa (panel,
barra lateral y Dock) cuando terminan fuera de tu vista.

**Estadísticas (⌘U).** Costo estimado, tokens, sesiones y aciertos de caché, por
hora o día, agente, modelo y proyecto; mapa de actividad, herramientas más
usadas, sesiones recientes y tiempo de trabajo dentro de Larviterm.

| Agente | Detección | Tokens y costo | Estado |
|---|---|---|---|
| Claude Code | sí | `~/.claude/projects` | el que publica Claude |
| OpenCode | sí | `opencode.db` (costo que él registra) | por actividad |
| Codex | sí | `~/.codex/sessions` (costo solo si añades precios) | por actividad |
| Kimi Code | sí | `~/.kimi-code/sessions` (costo solo si añades precios) | por actividad |
| Los demás | sí | — | por actividad |

**Uso del plan.** La cabecera de cada agente y la tarjeta inferior muestran cuánto llevas de la sesión (unas 5 horas), cuánto falta para que se
reinicie, el límite semanal y el contexto ocupado. Avisa en ámbar desde el 75 % y
en rojo desde el 90 %.

| Agente | De dónde sale |
|---|---|
| Claude Code (Pro, Max, Ultra) | su línea de estado, tras cada respuesta |
| Codex | los `rate_limits` de sus registros |
| Los demás | no lo publican: se muestran los tokens |

Para recibirlo, dentro de Larviterm (con zsh) `claude` se lanza con `--settings` y
una línea de estado propia. No se toca `~/.claude`, y si ya tienes una línea de
estado se sigue mostrando. No se añade en subcomandos, si pasas tu propio
`--settings` o si el proyecto define la suya. El dato cubre toda tu cuenta, pero
solo se refresca cuando responde un Claude abierto aquí. Se desactiva en
Configuración → Agentes.

**Archivos y editor (⇧⌘E).** El árbol del proyecto, a la derecha, con un icono
para cada tipo de archivo, las marcas de git y búsqueda por nombre. Un clic abre el
archivo en vista previa (en cursiva: la sustituye el siguiente); doble clic lo deja
fijo y ⌘ clic lo abre a la derecha, junto a tu terminal. Con clic derecho se crea,
se cambia el nombre, se mueve a la papelera o se abre con Neovim.

El editor es nativo: resaltado para unos 50 lenguajes, sangrado y pares automáticos,
buscar y reemplazar, comentar, mover y duplicar líneas. Respeta codificación (UTF-8
o Latin-1), saltos de línea, permisos y enlaces, y guarda de forma atómica. Si un
agente cambia el archivo se recarga solo; si tenías cambios sin guardar, eliges. No
se puede cerrar ni salir perdiendo cambios sin que pregunte. Límite: 10 MB de texto.
A la derecha, el mapa del código muestra el archivo en miniatura, con los colores de
la sintaxis: pulsa o arrastra en él para moverte (se quita en Configuración →
Apariencia). Si una línea no cabe, aparece también una barra horizontal.

En un repositorio git, el archivo muestra lo que cambió desde el último commit como
un diff: las líneas quitadas aparecen en rojo en su sitio (con su resaltado, pero no
se editan) y las nuevas o modificadas en verde, con la parte exacta que cambió más
marcada. Se compara con lo que tienes en el editor, guardado o no, y se pone al día
solo al hacer un commit o cambiar de rama. Al pasar el ratón por un cambio aparece
«Restaurar», que lo deja como en el último commit (se deshace con ⌘Z). La barra de
estado suma las líneas (+N −N); un clic ahí oculta el diff y deja solo una marca en
el margen (también en Configuración → Apariencia). ⌥F5 y ⇧⌥F5 saltan entre cambios.
Un archivo sin seguimiento sale entero como nuevo; uno ignorado, sin marcas.

Las imágenes se ven en el mismo panel: PNG, JPEG, GIF y WebP (también animados),
BMP, ICO, TIFF, SVG y otras, hasta 256 MB. Se ajustan al panel; ⌘+ y ⌘− (o ⌘ y la
rueda) las amplían, el doble clic pasa al tamaño real y se mueven arrastrando. ⌘C
copia la imagen, y si un agente la cambia se recarga sola. Las SVG tienen «Ver el
código» para editarlas. HEIC o AVIF se abren con su aplicación.

**Sesiones (⇧⌘H).** El historial de tus conversaciones con Claude Code, Codex,
OpenCode y Kimi Code, con búsqueda en todo el texto (sin distinguir acentos ni mayúsculas) y
filtros por agente y carpeta. ↑↓ y ↩ eligen y reanudan (⇧↩ divide); un clic
muestra cómo empezó, lo último que pediste y su consumo; el doble clic reanuda.
Con clic derecho se abre a la derecha, abajo o, en Claude Code, bifurcada. Cada una
se reanuda en su proyecto o, si no es de ninguno, en Raíz.
Si ya está abierta en un panel, lleva a él en lugar de duplicarla.

| Agente | Reanuda con |
|---|---|
| Claude Code | `claude --resume <id>` (en la carpeta donde empezó) |
| Codex | `codex resume <id>` |
| OpenCode | `opencode --session <id>` |
| Kimi Code | `kimi --session <id>` |

El índice guarda texto de tus conversaciones: se crea al abrir el panel por
primera vez, solo tu usuario puede leerlo y no sale de la Mac. Se desactiva, y se
borra, en Configuración → Agentes. No incluye razonamiento, herramientas ni
subagentes, y cada mensaje se indexa hasta 8 KB.

**Cambios (⇧⌘G).** Control de versiones del repositorio del panel activo:

- El botón principal cambia según el estado: preparar, commit, publicar, subir,
  traer o sincronizar. ⌘↩ en el mensaje hace commit.
- Diferencias con preparar, quitar o descartar por archivo y por bloque.
- Historial con grafo, commits sin subir y acciones: revertir, cherry-pick, rama.
- **Sesiones**: los cambios separados por la sesión de agente que los hizo (Claude
  Code, Codex, OpenCode o Kimi Code), según sus registros: lo que editó con sus
  herramientas y lo que cambió mientras ejecutaba una orden. Eliges una sesión y el
  commit (y la subida) lleva solo sus archivos; lo preparado y lo de las demás
  sesiones no se toca. Un archivo que cambiaron dos sesiones sale como «compartido»
  y se pregunta si incluirlo, y cada archivo se puede dejar fuera.
- Ramas, conflictos, enmendar y forzar subida (siempre `--force-with-lease`).
- Pull requests: crear el de la rama y ver sus comprobaciones; su tarjeta lleva a la
  sección de pull requests.
- «Redactar» propone el mensaje a partir del diff con el agente de la sesión: Claude
  Code, Codex, OpenCode o Kimi Code. Si hay varios abiertos eliges cuál, y se
  recuerda por repositorio. Corre aparte, sin herramientas, así que no toca su
  conversación.

Lo destructivo pide confirmación; los archivos sin seguimiento van a la papelera.
Usa tu `git`, así que respeta tu configuración, tus hooks y tus claves SSH.

**Pull requests (⌥⌘G).** Los del repositorio del panel activo, sin salir de la
terminal. Se filtran en abiertos, los que te piden revisar, los tuyos y cerrados, y
se buscan por título, autor, rama o «#número». Cada uno muestra su estado, la
revisión, sus comprobaciones y sus etiquetas; un clic lo despliega con su
descripción, los revisores, cada comprobación (con enlace) y si se puede fusionar.

- **Fusionar**, con los métodos que permita el repositorio (merge, squash o rebase)
  y borrando la rama si quieres. Solo se fusiona si su último commit es el que
  estabas viendo. Si estás en la rama destino y tu copia se queda atrás, un aviso
  ofrece traer lo fusionado antes de compilar o desplegar.
- **Revisar**: el agente de la sesión (Claude Code, Codex, OpenCode o Kimi Code;
  la flecha elige otro) revisa el diff y dice si se puede fusionar: los conflictos
  según GitHub y cada problema con su línea, su gravedad y el arreglo que propone.
  Corre aparte, como «Redactar», sin herramientas ni sesión. «Pedir cambios…» (o
  «Aprobar…») abre la respuesta redactada: los problemas que marques van como
  comentarios en sus líneas, con sugerencias que el autor aplica con un clic.
  Nada se publica sin que lo envíes.
- **Responder**: aprobar, pedir cambios o comentar a mano (⌘↩ envía). En los
  tuyos, comentar.
- **Ver cambios** abre su diff en la app (también con doble clic). «Cambiar a su
  rama» la trae y la deja activa, aunque venga de un fork.
- Con clic derecho: marcarlo como listo o volver a borrador, cerrarlo (pide
  confirmación) o reabrirlo, y copiar su enlace o su rama.
- El + de la cabecera crea el de la rama actual, como en el panel de cambios.

La lista se actualiza cada minuto mientras está a la vista y muestra los 50 más
recientes de cada estado. Usa `gh`: va al repositorio que él elija (en un fork, el
que fijes con `gh repo set-default`).

**GitHub.** En Configuración → GitHub se inicia sesión con un código de un solo
uso, sin escribir contraseñas en la app. Lo gestiona la herramienta oficial `gh`
(`brew install gh`), que guarda el token en el llavero de macOS.

**Actualizaciones.** Al abrirse y una vez al día, la app consulta en GitHub si hay
una versión nueva (las betas cuentan si la instalada es una, o si lo eliges). Si la
hay, lo avisa en la barra lateral; en Configuración → Acerca de se ven sus novedades
y se descarga. Antes de instalar nada comprueba que el archivo lo firmó la clave del
proyecto (Ed25519, `.sig` junto a cada archivo de la versión) y, en macOS, que la app
está intacta y es la versión anunciada. «Reiniciar y actualizar» sale con las
preguntas de siempre, instala y vuelve a abrir la app:

| Sistema | Cómo se instala |
|---|---|
| macOS | sustituye el `.app` (el anterior va a la Papelera); hay que tenerlo en una carpeta que tu usuario pueda cambiar, como Aplicaciones |
| Windows (instalado) | su instalador, en silencio, que conserva la configuración |
| Windows (zip portátil) | a mano: la app lleva a la página de la versión |

Las consultas y descargas usan `curl` del sistema, con sus certificados. Se
desactivan en Configuración → Acerca de (`updates.check`).

## Atajos

| | |
|---|---|
| ⌘P | paleta de comandos |
| ⌘R | historial de comandos |
| ⌘D / ⇧⌘D | dividir a la derecha / abajo |
| ⌥⌘ + flechas | moverse entre paneles |
| ⌃⌘ + flechas | redimensionar panel |
| ⇧⌘↩ | ampliar o restaurar panel |
| ⌘W | cerrar panel |
| ⌘T / ⌘N | pestaña nueva aquí / en Raíz |
| ⌘1 | ir a Raíz |
| ⌘2 … ⌘9 | ir a un proyecto abierto |
| ⌘O | buscar un proyecto |
| ⌥⌘1 … ⌥⌘9 | ir a un proyecto |
| ⌃⇥ | pestaña siguiente |
| ⌘J | ir al agente que te espera |
| ⌘U | estadísticas |
| ⇧⌘E | archivos del proyecto |
| ⌘S / ⌃G / ⌘/ | guardar / ir a línea / comentar (en el editor) |
| ⇧⌘H | historial de sesiones |
| ⇧⌘G | panel de cambios |
| ⌥⌘G | pull requests |
| ⌥⌘P | comandos guardados |
| ⌘F | buscar (regex) |
| ⌘↑ / ⌘↓ | bloque anterior / siguiente |
| ⌘B | barra lateral |
| ⇧⌘T | cambiar tema |
| ⌘, | configuración |

⌘ + clic abre enlaces. ⇧ + arrastrar selecciona aunque el programa capture el ratón.

En Windows cambian (Configuración → Atajos los muestra todos): Ctrl+Mayús+C / V
copian y pegan (también Ctrl+V), Ctrl+Mayús+T pestaña nueva, Ctrl+Mayús+W cerrar
panel, Alt+flechas moverse entre paneles, Alt+Mayús+flechas redimensionarlos,
F11 pantalla completa y Ctrl + clic abre enlaces.

## Configuración

⌘, abre la pantalla de configuración: todo se cambia desde ella, también los
precios por modelo (Configuración → Agentes). Se guarda en
`~/.config/larviterm/config.toml`, que también puedes editar a mano: «Editar
config.toml» lo abre en el editor de Larviterm y se aplica al guardarlo (los cambios
hechos desde la app conservan tus comentarios; ⇧⌘, lo recarga).

Los datos viven en `~/Library/Application Support/Larviterm`: `usage.db` (índice
de uso) y `sessions.db` (índice del historial), que se pueden borrar y se
reconstruyen; `limits/` (último uso publicado), `session.json`, `projects.json` y la
integración de shell.

## Cómo se calculan las cifras

- El **costo es una estimación a precio de API**. Con un plan de suscripción no es
  lo que pagas; sirve para comparar proyectos y días.
- La tabla de Anthropic es la oficial a 2026-11-30, con caché de 5 min y 1 h, modo
  rápido, región y búsquedas web. Un modelo sin precio conocido se muestra «sin
  precio» en lugar de inventarlo; se añade en Configuración → Agentes, que ofrece
  los modelos de tus registros que no lo tienen (se guarda en `[pricing]`).
- Claude Code escribe cada respuesta en varias líneas y la copia al reanudar: se
  cuenta una sola vez por identificador de mensaje.
- El proyecto de una sesión es la carpeta donde empezó.
- Sin identificador de sesión (todo menos Claude), el consumo en vivo de un panel
  se aproxima por carpeta: dos paneles con el mismo agente en la misma carpeta
  muestran la misma cifra.

## Desarrollo

```sh
cargo test                                          # pruebas
cargo test real_logs -- --ignored --nocapture       # contra tus registros reales
cargo test real_sessions -- --ignored --nocapture   # ídem, historial (solo recuentos)
cargo run                                           # en modo desarrollo
LARVITERM_SCRIPT=guion.txt cargo run --features automation   # guiones y capturas
./scripts/check-windows.sh --tests                  # ¿compila para Windows? (desde macOS)
cargo test real_releases -- --ignored --nocapture   # qué versión encontraría en GitHub
```

### Publicar una versión

1. Sube la versión en `Cargo.toml` (y `Cargo.lock`) y apunta los cambios en
   `CHANGELOG.md`.
2. Publica la versión en GitHub con la etiqueta `v<versión>` (pre-release si es una
   beta). Los flujos `macos.yml` y `windows.yml` compilan, prueban, firman y le
   suben el zip de macOS, el instalador y el zip de Windows, cada uno con su `.sig`.
   Si GitHub no los lanzara, se lanzan a mano sobre la etiqueta:
   `gh workflow run macos.yml --ref v<versión> -f publicar=true` (ídem `windows.yml`).

La firma usa el secreto `LARVITERM_CLAVE_FIRMA` del repositorio, la clave privada
cuya parte pública está en `PUBLIC_KEYS` (`src/update/mod.rs`). Sin ella, las apps ya
instaladas no aceptarían ninguna versión nueva: guarda una copia aparte. Para firmar
a mano: `cargo run --example firmar -- firmar --clave <archivo> <archivos…>`.

```
src/layout.rs      árbol de paneles (lógica pura)
src/projects.rs    accesos directos a carpetas
src/limits.rs      uso del plan (sesión, semana y contexto)
src/commands/      biblioteca de comandos y catálogo de fábrica
src/editor/        texto, historial, resaltado, lectura, guardado e imágenes
src/files/         árbol, iconos, marcas de git, búsqueda y operaciones
src/terminal/      PTY, emulador, bloques, teclado, ratón y dibujo
src/agents/        detección por proceso (libproc y sysctl; en Windows, sysinfo)
src/usage/         índice SQLite, lectores, precios e informes
src/sessions/      índice del historial (FTS5) y lectores por agente
src/git/           estado, diff, historial, operaciones, GitHub y pull requests
src/manual/        Modo Manual: protocolo de Claude Code, vista previa y diff
src/update/        actualizaciones: buscar, descargar, comprobar la firma, instalar
src/ui/            ventana, paleta, estadísticas, cambios, pull requests, sesiones y configuración
src/platform.rs    lo que depende del sistema (ventana, papelera, programas)
shell/zsh/         integración OSC 133
shell/pwsh/        lo mismo para PowerShell (Windows)
```

## Límites conocidos

- El editor no ajusta líneas largas, no tiene varios cursores ni servidor de
  lenguaje (LSP). Las gramáticas son las de Sublime/bat (`syntect` y `two-face`).
- Probada en macOS 27 con Apple Silicon. La versión de Windows está en pruebas.
- En Windows, los comandos de fábrica están pensados para zsh y bash: en PowerShell
  algunos no funcionan tal cual.
- El lector de Codex sigue su formato documentado, pero no se ha contrastado con
  registros reales con consumo.
- Las acciones sobre pull requests (crear, fusionar, revisar, cerrar…) y publicar
  repositorios usan `gh`; se han probado con un `gh` simulado, no contra un
  repositorio real, para no tocar nada de tu cuenta.
- El diff no resalta la sintaxis y los conflictos se resuelven en tu editor.
- El Modo Manual solo funciona con Claude Code, en una versión reciente (usa
  `--restricted`; si la tuya no lo admite, el panel pide `claude update`). Los demás
  agentes no permiten que otro programa apruebe cada cambio.
- bash funciona como terminal normal, sin bloques.
- Sin imágenes en línea (sixel, kitty graphics) ni ligaduras por defecto.
