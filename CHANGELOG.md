# Registro de cambios

## 0.20.0

- Mientras un agente trabaja, el equipo no entra en reposo por inactividad; la pantalla sí puede apagarse. Los agentes que esperan tu respuesta no cuentan, y al terminar el último el equipo vuelve a dormir con normalidad. Cerrar la tapa o elegir «Reposo» lo duerme igual. Se desactiva en Configuración → Agentes, «Mantener el equipo despierto». En macOS, además, el sistema ya no frena la app mientras está oculta.
- Al cerrar la ventana o salir con agentes trabajando, el aviso ofrece «Seguir en segundo plano»: no se cierra nada y los agentes terminan su tarea. En macOS la ventana se oculta y vuelve con un clic en el icono del Dock, que avisa cuando terminan; en Windows se minimiza y parpadea en la barra de tareas. Este aviso sale ahora antes que el de los archivos sin guardar.

## 0.19.0

- La pantalla de estadísticas (⌘U) tiene un diseño nuevo. Arriba quedan juntos y siempre a la vista todos los filtros (agente, costo o tokens, periodo), con una línea que dice qué periodo ves y con cuál se compara. Las tarjetas de resumen muestran la variación en una etiqueta y, debajo, lo que antes solo salía al pasar el ratón: los tokens de salida y de entrada, las respuestas de los modelos o los tokens sin precio. Los aciertos de caché llevan una barra.
- La gráfica de consumo usa un eje con números redondos ($50, $100, $150) y aprovecha mejor la altura. Marca el valor del día, la hora o la semana de más consumo, y arriba resume el promedio y el máximo.
- «Tiempo en Larviterm» pasa a la tarjeta «Por agente», donde cada agente lleva su icono. Al pasar el ratón por un agente, un modelo o un proyecto se ve su parte del total. «Cuándo trabajan» muestra también las horas sin actividad, una leyenda de la escala y la hora pico, y «Herramientas más usadas» ya no corta los nombres. Las tarjetas llevan icono y las filas de «Sesiones recientes» se resaltan al pasar el ratón.

## 0.18.0

- En un repositorio git, el editor muestra dentro del archivo lo que cambió desde el último commit, como un diff: las líneas quitadas aparecen en rojo en su sitio (con su resaltado, sin número y sin poder editarlas) y las nuevas o modificadas en verde. En una línea modificada, la parte exacta que cambió se marca más fuerte. Se compara con lo que tienes en el editor, guardado o no, y se pone al día solo al hacer un commit o cambiar de rama, también desde fuera de la app.
- Al escribir en una línea sin cambios, su versión anterior aparece encima en rojo y la línea en la que escribes no se mueve. Al pasar el ratón por un cambio aparece «Restaurar», que lo deja como en el último commit (se deshace con ⌘Z). ⌥F5 y ⇧⌥F5 saltan al cambio siguiente o al anterior, y el mapa del código muestra los cambios de todo el archivo.
- La barra de estado del editor suma las líneas añadidas y quitadas (+N −N). Un clic ahí oculta el diff y deja solo una marca en el margen: verde lo nuevo, azul lo modificado y rojo donde se quitaron líneas. También se cambia en Configuración → Apariencia. Un archivo sin seguimiento sale entero como nuevo; uno que git ignora, sin marcas.

## 0.17.0

- El panel de cambios tiene una pestaña «Sesiones», al lado de «Historial»: los cambios del repositorio separados por la sesión de agente que los hizo (Claude Code, Codex, OpenCode o Kimi Code), según sus registros locales. Cuenta lo que editó con sus herramientas y lo que cambió mientras ejecutaba una orden de terminal (marcado con ›_). Lo que no hizo ninguna sesión va en «Sin sesión».
- Eliges una sesión y el commit, y la subida, llevan solo sus archivos: lo preparado y lo de las demás sesiones no se toca. Cada archivo se puede dejar fuera, y «Redactar» describe solo los de la sesión elegida. Si otra sesión cambió el mismo archivo, sale como «compartido» y se pregunta si incluirlo; si ya tenías commits sin subir, avisa de que también se suben.

## 0.16.1

- Con el mapa del código visible, el editor ya no muestra la barra de desplazamiento vertical: el mapa ya indica dónde estás y se arrastra igual. El mapa ocupa ahora su hueco, pegado al borde derecho. Si quitas el mapa o el panel es demasiado estrecho para mostrarlo, la barra vuelve.

## 0.16.0

- Los paneles y las listas muestran una barra de desplazamiento cuando su contenido no cabe: archivos, cambios e historial, diff, sesiones, pull requests, la paleta, Configuración, las estadísticas, el Modo Manual, los menús de comandos y las listas de la barra lateral. Se arrastra, y un clic en su carril salta a ese punto.
- El editor tiene un mapa del código a la derecha: el archivo en miniatura, con los colores de la sintaxis y la parte que se ve marcada. Pulsa o arrastra en él para moverte; en los archivos largos avanza con el texto. Se quita en Configuración → Apariencia, y no aparece si el panel es estrecho.
- El editor también tiene barra horizontal cuando alguna línea no cabe. Su recorrido se mide con la línea más larga del archivo, así que ya no vuelve al principio al bajar a líneas cortas.

## 0.15.2

- En macOS, arrastrar una pestaña seguía moviendo la ventana entera: el arreglo de la 0.15.1 no bastaba en las versiones recientes de macOS. Ahora las pestañas se reordenan, y la ventana solo se mueve desde los huecos vacíos de la barra superior y de la cabecera de la barra lateral, y junto a los botones de la ventana cuando la barra lateral está oculta.

## 0.15.1

- En macOS, arrastrar una pestaña movía la ventana entera en lugar de cambiarla de sitio: macOS trataba toda la franja de arriba como barra de título. Ahora solo la mueven los huecos vacíos de la barra superior y de la cabecera de la barra lateral, y también el espacio junto a los botones de la ventana cuando la barra lateral está oculta.

## 0.15.0

- Las pestañas cambian de orden arrastrándolas: la que sueltas sobre otra ocupa su sitio, y la que estabas viendo sigue activa. Mientras la arrastras, una copia sigue al puntero y la de debajo se tiñe. El nuevo orden se guarda con la sesión.

## 0.14.0

- Las imágenes se ven en el mismo panel del editor: PNG, JPEG, GIF y WebP (también animados), BMP, ICO, TIFF, SVG y otras, hasta 256 MB. Se ajustan al panel; ⌘+ y ⌘− (o ⌘ y la rueda) las amplían, el doble clic pasa al tamaño real y se mueven arrastrando. ⌘C copia la imagen y, si un agente la cambia, se recarga sola. Las SVG tienen «Ver el código» para editarlas. HEIC, AVIF y otras que no se saben leer se abren con su aplicación.
- En el editor de código, el par de corchetes donde está el cursor lleva una guía de color: una línea baja por la sangría del bloque, de la línea que lo abre a la que lo cierra, y sus dos corchetes se tiñen del mismo color. En un par de una sola línea, un subrayado va de un corchete al otro. Vale el par que toca el cursor o, si no, el más cercano que lo encierra. El color cambia con la profundidad del bloque, y los corchetes dentro de cadenas y comentarios no cuentan.

## 0.13.1

- OpenCode 2 vuelve a verse: cambió dónde guarda las conversaciones y Larviterm seguía buscándolas en el sitio de antes. Con una instalación nueva (como suele pasar en Windows) no aparecía nada, ni su consumo en el panel ni sus sesiones en el historial. Ahora se leen las dos versiones, sin contar nada dos veces.
- La tarjeta de uso de la barra lateral muestra el agente del panel activo y cambia en cuanto pasas a otro. Claude Code y Codex: los límites de su plan, lo que lleva la conversación y sus tokens de hoy. OpenCode y Kimi Code, que no guardan los límites en tu equipo: los tokens de la conversación, el modelo, las respuestas y sus tokens de hoy. En una terminal sin agente se ve, como antes, lo de todos.

## 0.13.0

- Al volver a abrir Larviterm, cada panel que tenía un agente (Claude Code, Codex, OpenCode o Kimi Code) lo relanza en su carpeta y retoma su conversación. Si no se sabe cuál era, o aún no había ningún mensaje, se abre uno nuevo. Las opciones con que lo lanzaste (modelo, permisos) no se conservan; lo que tengas en sus ajustes, sí.
- De Claude Code se sabe la conversación exacta. De Codex, OpenCode y Kimi se deduce por su consumo en la carpeta, así que hace falta tener activado «Leer el consumo de los agentes» (Configuración → Agentes).
- «Reiniciar y actualizar» con agentes trabajando ya no obliga a cortarlos: ofrece «Reiniciar al terminar», y Larviterm espera a que todos estén en espera para actualizarse y reiniciarse solo. Un agente que te pide permiso cuenta como trabajando. Mientras, la barra lateral lo indica, y en Configuración → Acerca de puedes dejar de esperar o reiniciar ya.
- La espera se nota a partir de la próxima actualización: la que instala esta versión todavía la hace la anterior.
- El panel de sesiones abre en la carpeta del panel activo: su pestaña va primero y «Todas», después. Si estás en tu carpeta personal, se ven todas.

## 0.12.3

- Configuración → Acerca de ya no muestra el historial de cambios: la página queda corta y se ve completa de un vistazo, hasta «Incluir betas».

## 0.12.2

- «Redactar» y «Revisar» usan Kimi Code cuando es el agente de la sesión. Antes Kimi no sabía redactar, así que con él abierto se usaba otro de los instalados (normalmente Claude Code). Si hay varios abiertos, eliges cuál, como con los demás.
- Kimi corre aislado como el resto: sin herramientas ni subagentes, fuera del repositorio y sin tus skills ni tu AGENTS.md. Su sesión se borra al terminar, así que no aparece en la barra lateral ni en el historial de Kimi. Usa el modelo y el esfuerzo que tengas configurados en Kimi. En Windows se le manda menos diff, porque solo acepta el texto en la línea de órdenes.

## 0.12.1

- Al fusionar un pull request desde la app en la rama en la que estás, tu copia sigue sin lo fusionado hasta traerlo: compilar o desplegar antes deja fuera esos cambios. Ahora la app consulta el remoto al fusionar y, si tu rama se quedó atrás, lo avisa en la sección de pull requests con un botón «Traer» (solo avanza la rama, nunca mezcla historias).
- Si además tienes commits sin subir, el aviso te lleva a unirlos desde el panel de cambios. Desaparece solo en cuanto la rama está al día.

## 0.12.0

- «Revisar» en cada pull request abierto: el agente de la sesión (Claude Code, Codex u OpenCode; si hay varios, eliges cuál) revisa el diff y dice si se puede fusionar. Tiene en cuenta los conflictos según GitHub y los problemas del código, cada uno con su archivo y línea, su gravedad y, si el arreglo es claro, el código que propone.
- Corre aislado y en segundo plano, como «Redactar»: sin terminal, edición ni MCP, fuera del repositorio y sin guardar la sesión, así que no aparece en la barra lateral ni en el historial. El diff y la descripción los escribió otra persona: el agente solo devuelve texto y no obedece lo que diga el diff.
- Con problemas, «Pedir cambios…» abre la respuesta ya redactada, para editarla y enviarla. Cada problema va como comentario en su línea, con la sugerencia que el autor aplica con un clic en GitHub; las casillas eligen cuáles incluir. Si está todo bien, se ofrece «Aprobar…». Nada se publica sin que lo confirmes.
- La fila muestra cómo va (revisando, problemas, listo, contestado) sin desplegarla, y la revisión se marca como antigua si el pull request cambia después. Mientras revisa puedes seguir con otra cosa: avisa al terminar.
- El «Revisar…» de antes, para aprobar, pedir cambios o comentar a mano, ahora se llama «Responder…».

## 0.11.1

- macOS: «Desenfocar el fondo» ahora desenfoca de verdad. Con las versiones recientes de macOS el texto de las ventanas de detrás se seguía leyendo; ahora el desenfoque lo pone el servidor de ventanas, como en Terminal, y solo quedan manchas de color. Se nota con la opacidad de la ventana por debajo del 100 %.

## 0.11.0

- Los precios por modelo se ponen en Configuración → Agentes: se añaden, se cambian y se quitan sin salir de la app, y se ofrecen los modelos de tus registros que aún no tienen precio. Al guardarlos se recalculan los costos.
- «Editar config.toml» (en el menú, la paleta y Configuración → General) y «Editar el archivo» de los comandos abren el archivo en el editor de Larviterm, en lugar de la app que el sistema tenga para él, y se aplica al guardarlo.

- Sección de pull requests (⌥⌘G, o su icono junto al de Cambios): los del repositorio del panel activo, filtrados en abiertos, los que te piden revisar, los tuyos y cerrados, con búsqueda por título, autor, rama o número. Cada uno muestra su estado, revisión, comprobaciones y etiquetas; desplegado, su descripción, revisores, cada comprobación con su enlace y si se puede fusionar.
- Desde ahí se fusiona (merge, squash o rebase, según permita el repositorio, y borrando la rama si quieres; solo si su último commit es el que estabas viendo), se aprueba, se piden cambios o se comenta, se cambia a su rama, se marca como listo o vuelve a borrador, y se cierra o reabre. «Ver cambios» abre su diff dentro de la app.
- El pull request de la rama, en el panel de cambios, ahora lleva a esa sección en lugar de abrir el navegador. Los pull requests nuevos se crean desde las dos.

- El botón + de las pestañas abre un menú para elegir con qué empieza: una terminal, una con cualquiera de los agentes instalados (Claude Code, Codex, OpenCode, Kimi Code…) o el Modo Manual.
- Modo Manual: le pides algo a Claude Code con el modelo que elijas y responde solo con cambios en los archivos, sin explicaciones ni resúmenes (ahorra tokens; su porqué se ve en el código). Cada cambio espera a que entres en el archivo, veas su diff y lo apruebes o lo rechaces (con un motivo, que le llega). Nada se escribe antes. Si le falta algo, pregunta con opciones que se contestan ahí mismo.
- El Modo Manual solo puede leer y proponer cambios, sin terminal, y tu configuración de Claude Code no puede aprobar nada en su lugar. La pestaña avisa en ámbar (también en la barra lateral y el Dock) cuando te espera, y se restaura con su carpeta y su modelo.
- En el Modo Manual se pueden adjuntar imágenes (PNG, JPEG, GIF o WebP): arrastrándolas al panel, pegándolas con ⌘V o con el botón junto a «Enviar». Los vídeos se rechazan con un aviso, porque Claude no puede verlos.
- Los cambios propuestos se agrupan por archivo en la conversación, en un bloque por mensaje, en lugar de uno a uno; cada archivo desaparece de la lista en cuanto lo revisas.

- Cuatro temas oscuros nuevos, inspirados en los agentes: Claude, Codex, OpenCode y Kimi. Se eligen en Configuración → Apariencia, cuyas tarjetas ahora ocupan varias filas si la ventana es estrecha, o con `theme` en `config.toml`.

- Actualizaciones desde la propia app: al abrirse y una vez al día busca en GitHub una versión nueva, la anuncia en la barra lateral y, en Configuración → Acerca de, muestra sus novedades, la descarga, comprueba su firma y la instala al reiniciar. En macOS sustituye la app; en Windows usa el instalador. Se puede desactivar, y elegir si cuentan las betas.

- Versión para Windows (en pruebas): la terminal usa ConPTY, PowerShell es el shell por defecto y sus bloques de comandos funcionan como en zsh.
- En Windows los atajos siguen a Windows Terminal (Ctrl+Mayús o Alt) para no quitarle Ctrl a los programas, y ninguno usa Ctrl+Alt, que es AltGr en los teclados en español.
- Barra de título propia en Windows, con sus botones de minimizar, maximizar y cerrar, y que se puede arrastrar y encajar en los bordes.
- Detección de agentes en Windows, también de los instalados con npm, y aviso en la barra de tareas cuando uno te necesita.
- Las ayudas y la lista de atajos muestran las teclas de cada sistema.
- Kimi Code se reconoce como agente: aparece en la barra lateral con su estado, como los demás.
- Kimi Code también cuenta en las estadísticas (⌘U) —tokens, modelos, proyectos, herramientas y el consumo del panel donde corre— y sus sesiones salen en el historial (⇧⌘H) para buscarlas y reanudarlas con `kimi --session`. En Configuración → Agentes figura con «detección y consumo». Sus modelos no tienen precio conocido: se puede añadir en Configuración → Agentes.

## 0.10.0

- «Redactar» usa el agente de la sesión (Claude Code, Codex u OpenCode) en lugar de siempre Claude Code. Si hay varios abiertos, eliges cuál y se recuerda en cada repositorio; la flecha del botón permite cambiarlo.
- Corre en una llamada aparte, sin terminal, edición ni MCP: no toca la conversación abierta ni deja sesiones guardadas.
- OpenCode redacta con el modelo de la última sesión del repositorio.
- Se puede cancelar mientras redacta, y un proveedor propio de Codex que no responde falla enseguida en lugar de insistir.
- Un agente que escribe mucho en su salida ya no puede dejar «Redactando…» esperando.

## 0.9.0

- «Raíz» sustituye a la sección «Espacios»: una terminal convencional, en tu carpeta personal, siempre a mano en la barra lateral. Como cada proyecto ya es su espacio, no hace falta crear más.
- ⌘N abre una terminal nueva en Raíz desde cualquier sitio y ⌘1 lleva a ella; ⌘2–9 van a los proyectos abiertos.
- Las pestañas de los espacios sueltos pasan a Raíz al actualizar, sin perder ninguna. También las de un proyecto que se quita de la barra lateral.
- Las carpetas y sesiones que no son de ningún proyecto se abren en Raíz. Desaparece «Reanudar en un espacio nuevo».

## 0.8.3

- Comandos de Firebase Data Connect: emulador, compilar, generar SDK, ejecutar operaciones, Cloud SQL (diferencias, migración, consola, permisos) y despliegues.

## 0.8.2

- Los comandos de Node se separan en tres categorías: Node.js, npm y pnpm, cada una con los suyos (espacios de trabajo, publicación, caché y almacén, versiones…).

## 0.8.1

- Comandos de Firebase: sesión, proyectos, emuladores, despliegues, vistas previas, Functions, Firestore, usuarios y más.
- Icono propio para los archivos de Firebase en el panel.

## 0.8.0

- Comandos guardados: clic derecho en la terminal (o ⌥⌘P) para elegir entre más de 200 de fábrica, por categorías, y los tuyos. Un clic lo escribe; ▶ o ⌘ clic lo ejecuta.
- Guarda el comando de un bloque o lo que tengas seleccionado desde el mismo menú, o créalos y edítalos en Configuración → Comandos. También viven en `commands.toml`.
- Huecos rellenables: `{{rama}}` o `{{puerto=3000}}` se preguntan al usar el comando.
- El clic derecho abre un menú con copiar, pegar y abrir enlace, en lugar de pegar directamente.
- El cursor del editor y de los campos de texto parpadea como el de la terminal (Configuración → Terminal).

## 0.7.0

- Panel de archivos (⇧⌘E): el árbol del proyecto a la derecha, con iconos por tipo de archivo, marcas de git y búsqueda en todo el proyecto.
- Editor integrado: un clic abre el archivo en una pestaña, con resaltado de sintaxis, sangrado y pares automáticos, deshacer, buscar y reemplazar, comentar, mover y duplicar líneas.
- Los archivos conviven con las terminales: se dividen, se restauran al abrir y se recargan solos cuando un agente los cambia. Si hay cambios sin guardar, pregunta antes de perder nada.
- Crear, renombrar y mover a la papelera desde el panel; abrir en Neovim si está instalado.
- El panel de cambios muestra los mismos iconos y puede abrir cada archivo en el editor.

## 0.6.1

- La lista de agentes ya no repite el uso de la sesión: está en la tarjeta inferior.

## 0.6.0

- Cada proyecto es su propio espacio, con sus pestañas y divisiones independientes. Un clic lleva a él y lo deja como estaba; si no está abierto, lo crea.
- Las pestañas nuevas (⌘T) empiezan en la carpeta del proyecto, y las sesiones reanudadas se abren en el suyo.
- «Repartir pestañas en sus proyectos» lleva las que tengas en espacios sueltos a su proyecto, sin cerrar nada.
- «Espacios» muestra solo los sueltos. ⌘1–9 y ⇧⌘[ ] siguen el orden de la barra lateral.
- Al cerrar un espacio se vuelve al último visitado.

## 0.5.0

- Donde antes salía el precio ahora se ve el uso de tu plan: porcentaje de la sesión, cuánto falta para que se reinicie y el límite semanal. En la cabecera del panel, en la lista de agentes y en la tarjeta inferior.
- Contexto ocupado por cada conversación de Claude Code, también en el detalle del historial.
- Los datos los publica Claude Code en su línea de estado (o Codex en sus registros): sin credenciales ni peticiones. Se desactiva en Configuración → Agentes.
- El precio estimado sigue en las estadísticas (⌘U).

## 0.4.0

- Historial de sesiones (⇧⌘H): panel a la derecha con tus sesiones de Claude Code, Codex y OpenCode, agrupadas por fecha.
- Búsqueda en el texto de las conversaciones, sin distinguir acentos ni mayúsculas, con las coincidencias resaltadas.
- Reanudar en una pestaña, dividiendo o en un espacio nuevo; en Claude Code también bifurcar. Si la sesión ya está abierta, lleva a su terminal.
- Filtros por agente y por carpeta; «Ver sesiones de agentes» en el menú de cada proyecto.
- El índice es local y privado, y se puede desactivar (lo borra) en Configuración → Agentes.
- Los comandos que lanza Larviterm esperan a que el shell esté listo: ya no salen repetidos.
- El teclado vuelve a la terminal tras usar el menú de un proyecto.

## 0.3.0

- Proyectos en la barra lateral: accesos directos a tus carpetas. Un clic abre una terminal en esa carpeta; con clic derecho se divide, se abre como espacio o con un agente.
- Cada proyecto muestra su rama, sus terminales abiertas y los agentes que trabajan en él.
- Se añaden con +, arrastrando carpetas desde Finder o con la carpeta actual; se reordenan arrastrando.
- ⌘O busca y abre un proyecto; ⌥⌘1–9 abre uno directamente.
- La paleta de comandos incluye el panel de cambios, que faltaba.

## 0.2.0

- Pantalla de configuración (⌘,): apariencia, terminal, agentes, git, GitHub y atajos. Los cambios se aplican al momento y se guardan en config.toml sin perder tus comentarios.
- Inicio de sesión en GitHub con código de un solo uso, varias cuentas y cierre de sesión. El token queda en el llavero de macOS.
- Panel de cambios (⇧⌘G): preparar, descartar, commit, subir, traer y sincronizar el repositorio del panel activo.
- Visor de diferencias con operaciones por bloque.
- Historial con grafo de ramas y commits sin subir; revertir, cherry-pick y rama desde un commit.
- Ramas: cambiar, crear y publicar. Publicar repositorios y crear pull requests en GitHub, con el estado de sus comprobaciones.
- Redacción del mensaje de commit con Claude Code.

## 0.1.0

- Terminal con espacios, pestañas y paneles divididos.
- Bloques de comandos, búsqueda, paleta e historial.
- Detección de agentes de IA y estadísticas de uso.
