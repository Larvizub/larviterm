//! Comandos de fábrica. Ninguno se ejecuta solo: se escriben en la terminal.

use crate::assets::Icon;

pub struct Category {
    pub name: &'static str,
    pub icon: Icon,
    /// Programa sin el que la categoría no sirve.
    pub needs: Option<&'static str>,
    /// Nombre y comando.
    pub commands: &'static [(&'static str, &'static str)],
}

pub fn category(name: &str) -> Option<&'static Category> {
    CATEGORIES.iter().find(|c| c.name == name)
}

pub fn all() -> impl Iterator<Item = (&'static Category, &'static (&'static str, &'static str))> {
    CATEGORIES
        .iter()
        .flat_map(|c| c.commands.iter().map(move |b| (c, b)))
}

pub static CATEGORIES: &[Category] = &[
    Category {
        name: "Git",
        icon: Icon::Branch,
        needs: Some("git"),
        commands: &[
            ("Estado", "git status"),
            ("Estado breve", "git status -sb"),
            (
                "Historial en gráfico",
                "git log --oneline --graph --decorate --all -20",
            ),
            ("Cambios sin preparar", "git diff"),
            ("Cambios preparados", "git diff --staged"),
            ("Preparar todo", "git add -A"),
            ("Commit con mensaje", "git commit -m \"{{mensaje}}\""),
            ("Añadir al último commit", "git commit --amend --no-edit"),
            ("Subir", "git push"),
            ("Subir una rama nueva", "git push -u origin HEAD"),
            ("Traer con rebase", "git pull --rebase"),
            ("Consultar los remotos", "git fetch --all --prune"),
            ("Ver ramas", "git branch -vv"),
            ("Crear rama", "git switch -c {{rama}}"),
            ("Cambiar de rama", "git switch {{rama}}"),
            ("Volver a la rama anterior", "git switch -"),
            ("Unir una rama", "git merge {{rama}}"),
            ("Rebase sobre otra rama", "git rebase {{rama=main}}"),
            ("Guardar cambios aparte", "git stash push -m \"{{nota}}\""),
            ("Recuperar lo guardado", "git stash pop"),
            ("Ver lo guardado", "git stash list"),
            (
                "Deshacer el último commit (conserva los cambios)",
                "git reset --soft HEAD~1",
            ),
            ("Quitar de preparados", "git restore --staged {{archivo}}"),
            ("Descartar cambios de un archivo", "git restore {{archivo}}"),
            ("Quién cambió cada línea", "git blame {{archivo}}"),
            ("Historial de un archivo", "git log --follow -p {{archivo}}"),
            ("Ver un commit", "git show {{commit=HEAD}}"),
            ("Traer un commit de otra rama", "git cherry-pick {{commit}}"),
            (
                "Buscar en el historial",
                "git log -S \"{{texto}}\" --oneline",
            ),
            ("Commits por autor", "git shortlog -sn"),
            ("Etiquetas", "git tag -n"),
            ("Remotos", "git remote -v"),
            ("Clonar", "git clone {{url}}"),
        ],
    },
    Category {
        name: "Archivos y carpetas",
        icon: Icon::Folder,
        needs: None,
        commands: &[
            ("Listar con detalle", "ls -lah"),
            ("Listar por fecha", "ls -laht"),
            ("Carpeta actual", "pwd"),
            ("Volver a la carpeta anterior", "cd -"),
            ("Abrir en Finder", "open ."),
            ("Crear carpeta", "mkdir -p {{carpeta}}"),
            ("Copiar carpeta", "cp -R {{origen}} {{destino}}"),
            ("Mover o renombrar", "mv {{origen}} {{destino}}"),
            ("Tamaño de cada elemento", "du -sh * | sort -h"),
            ("Espacio en disco", "df -h"),
            (
                "Buscar por nombre",
                "find . -iname \"*{{texto}}*\" -not -path \"*/node_modules/*\"",
            ),
            (
                "Archivos grandes",
                "find . -type f -size +{{tamaño=50M}} -exec ls -lh {} +",
            ),
            (
                "Cambiados en el último día",
                "find . -type f -mtime -1 -not -path \"*/.git/*\"",
            ),
            ("Contar archivos", "find . -type f | wc -l"),
            ("Hacer ejecutable", "chmod +x {{archivo}}"),
            ("Crear enlace", "ln -s {{origen}} {{enlace}}"),
            ("Comparar carpetas", "diff -rq {{una}} {{otra}}"),
            (
                "Comprimir en .tar.gz",
                "tar -czf {{nombre}}.tar.gz {{carpeta}}",
            ),
            ("Extraer .tar.gz", "tar -xzf {{archivo}}"),
            ("Comprimir en .zip", "zip -r {{nombre}}.zip {{carpeta}}"),
            ("Extraer .zip", "unzip {{archivo}}"),
            ("Ver el contenido de un .zip", "unzip -l {{archivo}}"),
            ("Huella SHA-256", "shasum -a 256 {{archivo}}"),
        ],
    },
    Category {
        name: "Texto y búsqueda",
        icon: Icon::Search,
        needs: None,
        commands: &[
            (
                "Buscar texto en la carpeta",
                "grep -rn --exclude-dir={.git,node_modules,target} \"{{texto}}\" .",
            ),
            ("Seguir un archivo", "tail -f {{archivo}}"),
            ("Primeras líneas", "head -n {{líneas=20}} {{archivo}}"),
            ("Últimas líneas", "tail -n {{líneas=50}} {{archivo}}"),
            ("Contar líneas", "wc -l {{archivo}}"),
            (
                "Reemplazar texto en un archivo",
                "sed -i '' 's/{{buscar}}/{{reemplazo}}/g' {{archivo}}",
            ),
            (
                "Líneas repetidas, con su cuenta",
                "sort {{archivo}} | uniq -c | sort -rn",
            ),
            ("Comparar dos archivos", "diff -u {{uno}} {{otro}}"),
            ("Dar formato a un JSON", "python3 -m json.tool {{archivo}}"),
            (
                "Una columna de un archivo",
                "awk '{print ${{columna=1}}}' {{archivo}}",
            ),
            ("Codificar en base64", "base64 -i {{archivo}}"),
            ("Copiar un archivo al portapapeles", "pbcopy < {{archivo}}"),
            (
                "Guardar el portapapeles en un archivo",
                "pbpaste > {{archivo}}",
            ),
        ],
    },
    Category {
        name: "Procesos y sistema",
        icon: Icon::Chart,
        needs: None,
        commands: &[
            ("Procesos por CPU", "top -o cpu"),
            ("Procesos por memoria", "top -o mem"),
            (
                "Buscar un proceso",
                "ps aux | grep -i \"{{nombre}}\" | grep -v grep",
            ),
            (
                "Quién usa un puerto",
                "lsof -nP -iTCP:{{puerto=3000}} -sTCP:LISTEN",
            ),
            (
                "Liberar un puerto",
                "lsof -ti tcp:{{puerto=3000}} -sTCP:LISTEN | xargs kill",
            ),
            ("Terminar un proceso", "kill {{pid}}"),
            ("Forzar el cierre de un proceso", "kill -9 {{pid}}"),
            ("Terminar por nombre", "pkill -f \"{{nombre}}\""),
            ("Tiempo encendido y carga", "uptime"),
            ("Versión de macOS", "sw_vers"),
            ("Procesador", "sysctl -n machdep.cpu.brand_string"),
            ("Memoria", "vm_stat"),
            ("Batería", "pmset -g batt"),
            ("Evitar el reposo", "caffeinate -t {{segundos=3600}}"),
            ("Variables de entorno", "env | sort"),
            ("PATH, línea por línea", "echo $PATH | tr ':' '\\n'"),
            ("Dónde está un programa", "which -a {{programa}}"),
            ("Medir cuánto tarda", "time {{comando}}"),
            (
                "Repetir cada pocos segundos",
                "while true; do clear; {{comando}}; sleep {{segundos=2}}; done",
            ),
            ("Buscar en el historial", "history 1 | grep \"{{texto}}\""),
            ("Recargar zsh", "source ~/.zshrc"),
            ("Tareas programadas", "crontab -l"),
        ],
    },
    Category {
        name: "Red",
        icon: Icon::External,
        needs: None,
        commands: &[
            ("IP local", "ipconfig getifaddr en0"),
            ("IP pública", "curl -s https://ifconfig.me; echo"),
            ("Puertos a la escucha", "lsof -nP -iTCP -sTCP:LISTEN"),
            ("Probar conexión", "ping -c 4 {{host=1.1.1.1}}"),
            ("Consultar DNS", "dig +short {{dominio}}"),
            ("Ruta hasta un servidor", "traceroute {{host}}"),
            ("Probar un puerto", "nc -vz {{host}} {{puerto}}"),
            ("Velocidad de la conexión", "networkQuality"),
            ("Cabeceras de una web", "curl -I {{url}}"),
            ("Pedir un JSON", "curl -s {{url}} | python3 -m json.tool"),
            (
                "Enviar un JSON",
                "curl -X POST {{url}} -H \"Content-Type: application/json\" -d '{{json}}'",
            ),
            ("Descargar un archivo", "curl -LO {{url}}"),
            (
                "Servir esta carpeta por web",
                "python3 -m http.server {{puerto=8000}}",
            ),
            (
                "Vigencia de un certificado",
                "openssl s_client -connect {{dominio}}:443 -servername {{dominio}} </dev/null 2>/dev/null | openssl x509 -noout -dates",
            ),
            (
                "Vaciar la caché de DNS",
                "sudo dscacheutil -flushcache; sudo killall -HUP mDNSResponder",
            ),
        ],
    },
    Category {
        name: "SSH",
        icon: Icon::Key,
        needs: None,
        commands: &[
            ("Conectar", "ssh {{usuario}}@{{servidor}}"),
            (
                "Crear una clave",
                "ssh-keygen -t ed25519 -C \"{{comentario}}\"",
            ),
            (
                "Copiar la clave al servidor",
                "ssh-copy-id {{usuario}}@{{servidor}}",
            ),
            ("Copiar la clave pública", "pbcopy < ~/.ssh/id_ed25519.pub"),
            ("Claves cargadas", "ssh-add -l"),
            (
                "Cargar la clave en el llavero",
                "ssh-add --apple-use-keychain ~/.ssh/id_ed25519",
            ),
            (
                "Subir un archivo",
                "scp {{archivo}} {{usuario}}@{{servidor}}:{{destino=~/}}",
            ),
            (
                "Descargar un archivo",
                "scp {{usuario}}@{{servidor}}:{{archivo}} .",
            ),
            (
                "Sincronizar una carpeta",
                "rsync -avz --progress {{origen}}/ {{usuario}}@{{servidor}}:{{destino}}/",
            ),
            (
                "Túnel a un puerto remoto",
                "ssh -L {{puerto local=8080}}:localhost:{{puerto remoto=80}} {{usuario}}@{{servidor}}",
            ),
        ],
    },
    Category {
        name: "Agentes de IA",
        icon: Icon::Agent,
        needs: None,
        commands: &[
            ("Claude Code", "claude"),
            ("Claude: seguir la última sesión", "claude --continue"),
            ("Claude: elegir una sesión", "claude --resume"),
            ("Claude: pregunta rápida", "claude -p \"{{pregunta}}\""),
            ("Claude: servidores MCP", "claude mcp list"),
            ("Claude: actualizar", "claude update"),
            ("Codex", "codex"),
            ("Codex: seguir la última sesión", "codex resume --last"),
            ("Codex: tarea sin interfaz", "codex exec \"{{tarea}}\""),
            ("OpenCode", "opencode"),
            ("OpenCode: seguir la última sesión", "opencode --continue"),
            ("OpenCode: estadísticas", "opencode stats"),
            ("Kimi Code", "kimi"),
        ],
    },
    Category {
        name: "GitHub",
        icon: Icon::PullRequest,
        needs: Some("gh"),
        commands: &[
            ("Abrir el repositorio en la web", "gh repo view --web"),
            ("Crear pull request", "gh pr create --web"),
            ("Pull requests abiertos", "gh pr list"),
            ("Estado de mis pull requests", "gh pr status"),
            ("Probar un pull request", "gh pr checkout {{número}}"),
            ("Comprobaciones del pull request", "gh pr checks"),
            ("Incidencias abiertas", "gh issue list"),
            (
                "Crear incidencia",
                "gh issue create --title \"{{título}}\" --body \"{{detalle}}\"",
            ),
            ("Ejecuciones de Actions", "gh run list"),
            ("Seguir una ejecución", "gh run watch"),
            ("Registro de lo que falló", "gh run view --log-failed"),
            ("Sesión iniciada", "gh auth status"),
        ],
    },
    Category {
        name: "Node.js",
        icon: Icon::Js,
        needs: Some("node"),
        commands: &[
            ("Ejecutar un archivo", "node {{archivo=index.js}}"),
            (
                "Ejecutar y recargar al cambiar",
                "node --watch {{archivo=index.js}}",
            ),
            (
                "Ejecutar con un archivo .env",
                "node --env-file={{entorno=.env}} {{archivo=index.js}}",
            ),
            (
                "Ejecutar con más memoria",
                "node --max-old-space-size={{megas=4096}} {{archivo=index.js}}",
            ),
            ("Depurar", "node --inspect-brk {{archivo=index.js}}"),
            ("Pruebas integradas", "node --test"),
            ("Pruebas al cambiar", "node --test --watch"),
            ("Script de package.json", "node --run {{script}}"),
            ("Comprobar la sintaxis", "node --check {{archivo}}"),
            ("Evaluar una expresión", "node -p '{{expresión}}'"),
            ("Consola interactiva", "node"),
            ("Versión", "node -v"),
            ("Versiones de sus componentes", "node -p process.versions"),
        ],
    },
    Category {
        name: "npm",
        icon: Icon::Npm,
        needs: Some("npm"),
        commands: &[
            ("Crear package.json", "npm init -y"),
            ("Crear un proyecto", "npm create {{plantilla=vite@latest}}"),
            ("Instalar dependencias", "npm install"),
            ("Instalación limpia", "npm ci"),
            ("Añadir un paquete", "npm install {{paquete}}"),
            ("Añadir para desarrollo", "npm install -D {{paquete}}"),
            ("Instalar global", "npm install -g {{paquete}}"),
            ("Quitar un paquete", "npm uninstall {{paquete}}"),
            ("Modo desarrollo", "npm run dev"),
            ("Iniciar", "npm start"),
            ("Compilar", "npm run build"),
            ("Pruebas", "npm test"),
            ("Ver los scripts", "npm run"),
            ("Ejecutar un script", "npm run {{script}}"),
            ("Ejecutar sin instalar", "npx {{paquete}}"),
            ("Paquetes desactualizados", "npm outdated"),
            ("Actualizar paquetes", "npm update"),
            ("Revisar vulnerabilidades", "npm audit"),
            ("Corregir vulnerabilidades", "npm audit fix"),
            ("Dependencias directas", "npm list --depth=0"),
            ("Paquetes globales", "npm list -g --depth=0"),
            ("Por qué está un paquete", "npm explain {{paquete}}"),
            ("Información de un paquete", "npm view {{paquete}}"),
            ("Versiones de un paquete", "npm view {{paquete}} versions"),
            ("Buscar paquetes", "npm search {{texto}}"),
            ("Simplificar dependencias", "npm dedupe"),
            (
                "Espacio de trabajo: un script en uno",
                "npm run {{script}} --workspace={{paquete}}",
            ),
            (
                "Espacio de trabajo: un script en todos",
                "npm run {{script}} --workspaces --if-present",
            ),
            ("Subir la versión", "npm version {{tipo=patch}}"),
            ("Ensayar la publicación", "npm publish --dry-run"),
            ("Publicar", "npm publish"),
            ("Iniciar sesión", "npm login"),
            ("Sesión iniciada", "npm whoami"),
            ("Configuración", "npm config list"),
            ("Comprobar la caché", "npm cache verify"),
            ("Diagnóstico", "npm doctor"),
            ("Actualizar npm", "npm install -g npm@latest"),
            ("Versión", "npm -v"),
        ],
    },
    Category {
        name: "pnpm",
        icon: Icon::Pnpm,
        needs: Some("pnpm"),
        commands: &[
            ("Crear package.json", "pnpm init"),
            ("Crear un proyecto", "pnpm create {{plantilla=vite}}"),
            ("Instalar dependencias", "pnpm install"),
            (
                "Instalar sin tocar el lockfile",
                "pnpm install --frozen-lockfile",
            ),
            ("Añadir un paquete", "pnpm add {{paquete}}"),
            ("Añadir para desarrollo", "pnpm add --save-dev {{paquete}}"),
            ("Instalar global", "pnpm add -g {{paquete}}"),
            ("Quitar un paquete", "pnpm remove {{paquete}}"),
            ("Modo desarrollo", "pnpm dev"),
            ("Iniciar", "pnpm start"),
            ("Compilar", "pnpm build"),
            ("Pruebas", "pnpm test"),
            ("Ver los scripts", "pnpm run"),
            ("Ejecutar un script", "pnpm run {{script}}"),
            ("Ejecutar sin instalar", "pnpm dlx {{paquete}}"),
            (
                "Ejecutar un programa del proyecto",
                "pnpm exec {{programa}}",
            ),
            ("Paquetes desactualizados", "pnpm outdated"),
            ("Actualizar paquetes", "pnpm update"),
            (
                "Elegir qué actualizar",
                "pnpm update --interactive --latest",
            ),
            ("Revisar vulnerabilidades", "pnpm audit"),
            ("Corregir vulnerabilidades", "pnpm audit --fix"),
            ("Dependencias directas", "pnpm list --depth 0"),
            ("Paquetes globales", "pnpm list -g --depth 0"),
            ("Por qué está un paquete", "pnpm why {{paquete}}"),
            ("Licencias", "pnpm licenses list"),
            ("Simplificar dependencias", "pnpm dedupe"),
            ("Permitir scripts de instalación", "pnpm approve-builds"),
            ("Scripts de instalación bloqueados", "pnpm ignored-builds"),
            (
                "Espacio de trabajo: un script en uno",
                "pnpm --filter {{paquete}} {{script}}",
            ),
            (
                "Espacio de trabajo: añadir a uno",
                "pnpm --filter {{paquete}} add {{dependencia}}",
            ),
            (
                "Espacio de trabajo: añadir a la raíz",
                "pnpm add -w {{paquete}}",
            ),
            ("Espacio de trabajo: compilar todo", "pnpm -r build"),
            (
                "Espacio de trabajo: desarrollo en paralelo",
                "pnpm -r --parallel dev",
            ),
            ("Espacio de trabajo: proyectos", "pnpm -r list --depth -1"),
            ("Importar de package-lock.json", "pnpm import"),
            ("Quitar las carpetas node_modules", "pnpm clean"),
            ("Almacén: dónde está", "pnpm store path"),
            ("Almacén: limpiar lo que no se usa", "pnpm store prune"),
            ("Ensayar la publicación", "pnpm publish --dry-run"),
            ("Publicar", "pnpm publish"),
            ("Configuración", "pnpm config list"),
            ("Instalar Node LTS", "pnpm runtime set node lts -g"),
            ("Actualizar pnpm", "pnpm self-update"),
            ("Versión", "pnpm -v"),
        ],
    },
    Category {
        name: "Firebase",
        icon: Icon::Flame,
        needs: Some("firebase"),
        commands: &[
            ("Iniciar sesión", "firebase login"),
            (
                "Iniciar sesión sin navegador local",
                "firebase login --no-localhost",
            ),
            ("Renovar la sesión", "firebase login --reauth"),
            ("Cuentas", "firebase login:list"),
            ("Cerrar sesión", "firebase logout"),
            ("Mis proyectos", "firebase projects:list"),
            ("Proyecto activo", "firebase use"),
            ("Cambiar de proyecto", "firebase use {{proyecto}}"),
            ("Vincular otro proyecto", "firebase use --add"),
            ("Configurar esta carpeta", "firebase init"),
            ("Configurar Hosting", "firebase init hosting"),
            ("Configurar Functions", "firebase init functions"),
            ("Configurar Firestore", "firebase init firestore"),
            ("Configurar Data Connect", "firebase init dataconnect"),
            ("Configurar emuladores", "firebase init emulators"),
            ("Emuladores: arrancar", "firebase emulators:start"),
            (
                "Emuladores: solo algunos",
                "firebase emulators:start --only {{servicios=auth,firestore,functions}}",
            ),
            (
                "Emuladores: conservar los datos",
                "firebase emulators:start --import={{carpeta=./datos-emulador}} --export-on-exit",
            ),
            (
                "Emuladores: depurar Functions",
                "firebase emulators:start --inspect-functions",
            ),
            (
                "Emuladores: guardar los datos",
                "firebase emulators:export {{carpeta=./datos-emulador}}",
            ),
            (
                "Emuladores: ejecutar pruebas",
                "firebase emulators:exec \"{{comando=npm test}}\"",
            ),
            ("Servir Hosting en local", "firebase serve --only hosting"),
            ("Desplegar todo", "firebase deploy"),
            ("Ensayar el despliegue", "firebase deploy --dry-run"),
            ("Desplegar con nota", "firebase deploy -m \"{{nota}}\""),
            ("Desplegar Hosting", "firebase deploy --only hosting"),
            ("Desplegar Functions", "firebase deploy --only functions"),
            (
                "Desplegar una función",
                "firebase deploy --only functions:{{función}}",
            ),
            (
                "Desplegar reglas de Firestore",
                "firebase deploy --only firestore:rules",
            ),
            (
                "Desplegar índices de Firestore",
                "firebase deploy --only firestore:indexes",
            ),
            (
                "Desplegar reglas de Storage",
                "firebase deploy --only storage",
            ),
            (
                "Desplegar reglas de Realtime Database",
                "firebase deploy --only database",
            ),
            (
                "Desplegar Data Connect",
                "firebase deploy --only dataconnect",
            ),
            (
                "Desplegar un servicio de Data Connect",
                "firebase deploy --only dataconnect:{{servicio}}",
            ),
            (
                "Desplegar el esquema de Data Connect",
                "firebase deploy --only dataconnect:{{servicio}}:schema",
            ),
            (
                "Desplegar un conector de Data Connect",
                "firebase deploy --only dataconnect:{{servicio}}:{{conector}}",
            ),
            (
                "Vista previa: publicar",
                "firebase hosting:channel:deploy {{canal=prueba}} --expires {{caducidad=7d}}",
            ),
            ("Vista previa: canales", "firebase hosting:channel:list"),
            (
                "Vista previa: pasar a producción",
                "firebase hosting:clone {{sitio}}:{{canal}} {{sitio}}:live",
            ),
            ("Sitios de Hosting", "firebase hosting:sites:list"),
            ("Functions: lista", "firebase functions:list"),
            (
                "Functions: registro",
                "firebase functions:log -n {{líneas=50}}",
            ),
            (
                "Functions: registro de una",
                "firebase functions:log --only {{función}}",
            ),
            ("Functions: consola", "firebase functions:shell"),
            (
                "Functions: guardar un secreto",
                "firebase functions:secrets:set {{NOMBRE}}",
            ),
            (
                "Functions: datos de un secreto",
                "firebase functions:secrets:get {{NOMBRE}}",
            ),
            (
                "Firestore: bases de datos",
                "firebase firestore:databases:list",
            ),
            ("Firestore: índices", "firebase firestore:indexes"),
            (
                "Realtime Database: leer una ruta",
                "firebase database:get {{ruta=/}} --pretty",
            ),
            (
                "Realtime Database: instancias",
                "firebase database:instances:list",
            ),
            (
                "Data Connect: emulador",
                "firebase emulators:start --only dataconnect",
            ),
            (
                "Data Connect: emulador con autenticación",
                "firebase emulators:start --only auth,dataconnect",
            ),
            (
                "Data Connect: compilar esquema y conectores",
                "firebase dataconnect:compile",
            ),
            (
                "Data Connect: generar los SDK",
                "firebase dataconnect:sdk:generate",
            ),
            (
                "Data Connect: generar los SDK al cambiar",
                "firebase dataconnect:sdk:generate --watch",
            ),
            (
                "Data Connect: configurar el SDK en la app",
                "firebase init dataconnect:sdk",
            ),
            (
                "Data Connect: crear un resolver",
                "firebase init dataconnect:resolver",
            ),
            (
                "Data Connect: servicios desplegados",
                "firebase dataconnect:services:list",
            ),
            (
                "Data Connect: ejecutar una operación",
                "firebase dataconnect:execute {{archivo}} {{operación}}",
            ),
            (
                "Data Connect: ejecutar con variables",
                "firebase dataconnect:execute {{archivo}} {{operación}} --variables '{{variables en JSON}}'",
            ),
            (
                "Data Connect: ejecutar en el emulador",
                "FIREBASE_DATA_CONNECT_EMULATOR_HOST={{host=127.0.0.1:9399}} firebase dataconnect:execute {{archivo}} {{operación}}",
            ),
            (
                "Data Connect: diferencias con Cloud SQL",
                "firebase dataconnect:sql:diff",
            ),
            (
                "Data Connect: migrar Cloud SQL al esquema",
                "firebase dataconnect:sql:migrate",
            ),
            (
                "Data Connect: preparar Cloud SQL",
                "firebase dataconnect:sql:setup",
            ),
            (
                "Data Connect: consola SQL",
                "firebase dataconnect:sql:shell",
            ),
            (
                "Data Connect: dar acceso a la base",
                "firebase dataconnect:sql:grant --role {{rol=reader}} --email {{correo}}",
            ),
            (
                "Usuarios: exportar",
                "firebase auth:export {{archivo=usuarios.json}}",
            ),
            (
                "Usuarios: importar",
                "firebase auth:import {{archivo=usuarios.json}}",
            ),
            ("Aplicaciones", "firebase apps:list"),
            (
                "Crear aplicación web",
                "firebase apps:create WEB \"{{nombre}}\"",
            ),
            (
                "Configuración del SDK",
                "firebase apps:sdkconfig {{plataforma=WEB}}",
            ),
            ("Remote Config", "firebase remoteconfig:get"),
            (
                "Remote Config: versiones",
                "firebase remoteconfig:versions:list",
            ),
            ("Extensiones", "firebase ext:list"),
            (
                "App Hosting: servicios",
                "firebase apphosting:backends:list",
            ),
            (
                "Repartir una app a probadores",
                "firebase appdistribution:distribute {{archivo}} --app {{id de la app}} --groups \"{{grupos}}\"",
            ),
            ("Abrir la consola web", "firebase open"),
            ("Abrir el sitio publicado", "firebase open hosting:site"),
            ("Versión de la CLI", "firebase --version"),
            ("Ayuda de un comando", "firebase help {{comando=deploy}}"),
        ],
    },
    Category {
        name: "Python",
        icon: Icon::Python,
        needs: Some("python3"),
        commands: &[
            ("Crear entorno virtual", "python3 -m venv .venv"),
            ("Activar el entorno", "source .venv/bin/activate"),
            ("Salir del entorno", "deactivate"),
            ("Instalar requisitos", "pip install -r requirements.txt"),
            ("Instalar un paquete", "pip install {{paquete}}"),
            ("Guardar requisitos", "pip freeze > requirements.txt"),
            ("Paquetes desactualizados", "pip list --outdated"),
            ("Ejecutar un archivo", "python3 {{archivo=main.py}}"),
            ("Ejecutar un módulo", "python3 -m {{módulo}}"),
            ("Pruebas", "pytest -q"),
            ("Consola interactiva", "python3"),
            ("Versión", "python3 --version"),
        ],
    },
    Category {
        name: "Rust",
        icon: Icon::Rust,
        needs: Some("cargo"),
        commands: &[
            ("Compilar", "cargo build"),
            ("Compilar optimizado", "cargo build --release"),
            ("Ejecutar", "cargo run"),
            ("Pruebas", "cargo test"),
            ("Una prueba", "cargo test {{nombre}} -- --nocapture"),
            ("Comprobar", "cargo check"),
            ("Clippy", "cargo clippy --all-targets"),
            ("Dar formato", "cargo fmt"),
            ("Añadir dependencia", "cargo add {{paquete}}"),
            ("Actualizar dependencias", "cargo update"),
            ("Árbol de dependencias", "cargo tree"),
            ("Documentación", "cargo doc --open"),
            ("Actualizar Rust", "rustup update"),
        ],
    },
    Category {
        name: "Docker",
        icon: Icon::Docker,
        needs: Some("docker"),
        commands: &[
            ("Contenedores en marcha", "docker ps"),
            ("Todos los contenedores", "docker ps -a"),
            ("Imágenes", "docker images"),
            (
                "Registro de un contenedor",
                "docker logs -f --tail 100 {{contenedor}}",
            ),
            (
                "Entrar en un contenedor",
                "docker exec -it {{contenedor}} sh",
            ),
            ("Detener un contenedor", "docker stop {{contenedor}}"),
            ("Compilar imagen", "docker build -t {{nombre}} ."),
            (
                "Ejecutar imagen",
                "docker run --rm -it -p {{puerto=8080}}:{{puerto del contenedor=80}} {{imagen}}",
            ),
            ("Compose: arrancar", "docker compose up -d"),
            ("Compose: reconstruir", "docker compose up -d --build"),
            ("Compose: registro", "docker compose logs -f --tail 100"),
            ("Compose: detener", "docker compose down"),
            ("Consumo en vivo", "docker stats"),
            ("Espacio ocupado", "docker system df"),
            ("Borrar lo que no se usa", "docker system prune"),
            ("Volúmenes", "docker volume ls"),
        ],
    },
    Category {
        name: "Kubernetes",
        icon: Icon::Package,
        needs: Some("kubectl"),
        commands: &[
            ("Pods", "kubectl get pods"),
            ("Pods de todos los espacios", "kubectl get pods -A"),
            ("Registro de un pod", "kubectl logs -f {{pod}}"),
            ("Detalle de un pod", "kubectl describe pod {{pod}}"),
            ("Entrar en un pod", "kubectl exec -it {{pod}} -- sh"),
            ("Aplicar un archivo", "kubectl apply -f {{archivo}}"),
            ("Servicios", "kubectl get svc"),
            (
                "Redirigir un puerto",
                "kubectl port-forward {{pod}} {{local=8080}}:{{remoto=80}}",
            ),
            ("Contextos", "kubectl config get-contexts"),
            (
                "Cambiar de contexto",
                "kubectl config use-context {{contexto}}",
            ),
            (
                "Reiniciar un despliegue",
                "kubectl rollout restart deployment/{{despliegue}}",
            ),
        ],
    },
    Category {
        name: "Bases de datos",
        icon: Icon::Database,
        needs: None,
        commands: &[
            ("SQLite: abrir", "sqlite3 {{archivo}}"),
            ("SQLite: tablas", "sqlite3 {{archivo}} .tables"),
            (
                "PostgreSQL: conectar",
                "psql -h {{host=localhost}} -U {{usuario=postgres}} {{base}}",
            ),
            ("PostgreSQL: bases", "psql -U {{usuario=postgres}} -l"),
            (
                "PostgreSQL: copia",
                "pg_dump -U {{usuario=postgres}} {{base}} > {{archivo=copia.sql}}",
            ),
            (
                "MySQL: conectar",
                "mysql -h {{host=localhost}} -u {{usuario=root}} -p {{base}}",
            ),
            (
                "MySQL: copia",
                "mysqldump -u {{usuario=root}} -p {{base}} > {{archivo=copia.sql}}",
            ),
            ("Redis: comprobar", "redis-cli ping"),
            (
                "MongoDB: conectar",
                "mongosh {{url=mongodb://localhost:27017}}",
            ),
        ],
    },
    Category {
        name: "Homebrew",
        icon: Icon::Archive,
        needs: Some("brew"),
        commands: &[
            ("Actualizar todo", "brew update && brew upgrade"),
            ("Instalar", "brew install {{paquete}}"),
            (
                "Instalar una aplicación",
                "brew install --cask {{aplicación}}",
            ),
            ("Desinstalar", "brew uninstall {{paquete}}"),
            ("Buscar", "brew search {{texto}}"),
            ("Información", "brew info {{paquete}}"),
            ("Lo instalado", "brew list"),
            ("Desactualizados", "brew outdated"),
            ("Servicios", "brew services list"),
            (
                "Reiniciar un servicio",
                "brew services restart {{servicio}}",
            ),
            ("Liberar espacio", "brew cleanup"),
            ("Diagnóstico", "brew doctor"),
        ],
    },
    Category {
        name: "macOS",
        icon: Icon::Settings,
        needs: None,
        commands: &[
            ("Abrir una aplicación", "open -a \"{{aplicación}}\""),
            ("Abrir una web", "open {{url}}"),
            ("Buscar con Spotlight", "mdfind -name \"{{texto}}\""),
            (
                "Mostrar archivos ocultos en Finder",
                "defaults write com.apple.finder AppleShowAllFiles -bool true && killall Finder",
            ),
            (
                "Esconder archivos ocultos en Finder",
                "defaults write com.apple.finder AppleShowAllFiles -bool false && killall Finder",
            ),
            ("Reiniciar el Dock", "killall Dock"),
            ("Reiniciar Finder", "killall Finder"),
            ("Actualizaciones del sistema", "softwareupdate -l"),
            ("Discos", "diskutil list"),
            (
                "Cambiar el tamaño de una imagen",
                "sips -Z {{ancho=1280}} {{imagen}}",
            ),
            (
                "Convertir una imagen a JPG",
                "sips -s format jpeg {{imagen}} --out {{salida}}.jpg",
            ),
            (
                "Quitar la cuarentena de una app",
                "xattr -dr com.apple.quarantine \"{{ruta}}\"",
            ),
            ("Leer en voz alta", "say \"{{texto}}\""),
            ("Suspender", "pmset sleepnow"),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn the_catalogue_is_sound() {
        let mut seen = HashSet::new();
        let mut names = HashSet::new();
        for (c, (name, command)) in all() {
            assert!(!name.trim().is_empty() && !command.trim().is_empty());
            assert!(seen.insert(*command), "repetido: {command}");
            assert!(names.insert((c.name, *name)), "nombre repetido: {name}");
            assert!(!command.contains(['\n', '\r', '\u{1b}']), "{command}");
            // Todo hueco está bien escrito.
            let filled = crate::commands::fill(command, &Default::default());
            assert!(
                crate::commands::fields(&filled).is_empty() && !filled.contains("{{"),
                "{command}"
            );
        }
        assert!(seen.len() > 200, "{}", seen.len());
        let unique: HashSet<_> = CATEGORIES.iter().map(|c| c.name).collect();
        assert_eq!(unique.len(), CATEGORIES.len());
    }

    /// Todos los comandos son sintaxis válida de zsh.
    #[cfg(unix)]
    #[test]
    fn every_command_parses() {
        for (_, (name, command)) in all() {
            let values = crate::commands::fields(command)
                .into_iter()
                .map(|f| (f.name, "valor".to_string()))
                .collect();
            let filled = crate::commands::fill(command, &values);
            let out = std::process::Command::new("/bin/zsh")
                .args(["-f", "-n", "-c", &filled])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{name}: {filled}\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    /// Nada borra datos con solo elegirlo.
    #[test]
    fn nothing_destructive() {
        for (_, (_, command)) in all() {
            for bad in [
                "rm -rf",
                "rm -r ",
                "mkfs",
                "dd if=",
                "--hard",
                "push -f",
                "--force",
                "prune -a",
                "clean -fd",
            ] {
                assert!(!command.contains(bad), "{command}");
            }
        }
    }
}
