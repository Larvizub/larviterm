//! Claude Code por su protocolo de SDK: mensajes JSON por línea en la entrada y
//! la salida, y cada permiso preguntado a la app (`--permission-prompt-tool
//! stdio`), que es quien lo concede o no.

use serde_json::{Value, json};

use super::{Attachment, Event, Model};

/// Lo único que puede usar: leer, buscar, proponer cambios y preguntar. Sin
/// terminal ni red, nada escribe en el disco sin pasar por la app.
pub const TOOLS: &str = "Read,Glob,Grep,Edit,Write,AskUserQuestion";
/// Lo que no necesita aprobación.
const READ_ONLY: &str = "Read,Glob,Grep";

/// Sin texto: el usuario juzga por el diff, y así no se gastan tokens en
/// planes ni resúmenes. Probado con Claude Code 2.1: sin la última frase el
/// modelo acaba resumiendo lo hecho.
const PROMPT: &str = "Estás en el Modo Manual de Larviterm. El usuario no lee mensajes tuyos: \
solo revisa tus cambios en el diff, uno a uno, y entiende tus decisiones viendo el código. Por \
eso no escribas texto: ni planes, ni explicaciones, ni resúmenes. Responde únicamente con \
herramientas: lee lo que necesites y propón los cambios con Edit o Write, todos en el mismo \
mensaje si puedes. Si te falta información imprescindible para hacerlos o hay varias opciones \
razonables, pregunta con AskUserQuestion, con opciones concretas, en vez de suponer. Si el \
usuario rechaza un cambio, ten en cuenta su motivo y propón otro o pregunta; no repitas el \
mismo. No hay terminal. Cuando hayas propuesto los cambios, termina con un mensaje que diga \
solo «Listo.», sin nada más: no confirmes ni resumas lo hecho. Solo si no puedes cambiar nada, \
dilo en una frase.";

/// Lo que dice al terminar cuando ha hecho su trabajo.
pub const DONE: &str = "Listo.";

/// Argumentos de `claude`.
///
/// `--restricted` ignora la configuración del usuario y del proyecto: ni su modo
/// de permisos (p. ej. `auto`) ni sus reglas o hooks pueden aprobar un cambio
/// en su lugar.
pub fn args(model: Option<&str>, resume: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
        "--permission-prompt-tool",
        "stdio",
        "--permission-mode",
        "default",
        "--restricted",
        "--strict-mcp-config",
        "--tools",
        TOOLS,
        "--allowedTools",
        READ_ONLY,
        "--append-system-prompt",
        PROMPT,
    ]
    .map(String::from)
    .into();
    if let Some(model) = model.filter(|m| !m.is_empty() && *m != "default") {
        out.extend(["--model".into(), model.into()]);
    }
    if let Some(session) = resume {
        out.extend(["--resume".into(), session.into()]);
    }
    out
}

/// Identificador de la petición de arranque, cuya respuesta trae los modelos.
pub const INIT: &str = "larviterm-init";

pub fn initialize() -> String {
    request(INIT, json!({ "subtype": "initialize" }))
}

pub fn set_model(id: &str, model: &str) -> String {
    request(id, json!({ "subtype": "set_model", "model": model }))
}

pub fn interrupt(id: &str) -> String {
    request(id, json!({ "subtype": "interrupt" }))
}

fn request(id: &str, body: Value) -> String {
    json!({ "type": "control_request", "request_id": id, "request": body }).to_string()
}

/// Un mensaje del usuario; con imágenes, van antes del texto.
pub fn user_message(text: &str, images: &[Attachment]) -> String {
    let content = if images.is_empty() {
        json!(text)
    } else {
        let mut blocks: Vec<Value> = images
            .iter()
            .map(|a| {
                json!({
                    "type": "image",
                    "source": { "type": "base64", "media_type": a.media_type, "data": a.base64() },
                })
            })
            .collect();
        // Un bloque de texto vacío lo rechaza la API.
        if !text.is_empty() {
            blocks.push(json!({ "type": "text", "text": text }));
        }
        Value::Array(blocks)
    };
    json!({
        "type": "user",
        "session_id": "",
        "message": { "role": "user", "content": content },
        "parent_tool_use_id": null,
    })
    .to_string()
}

/// Concede un permiso; `input` es lo que usará la herramienta (con las
/// respuestas, si era una pregunta).
pub fn allow(request: &str, input: &Value) -> String {
    respond(
        request,
        json!({ "behavior": "allow", "updatedInput": input }),
    )
}

/// Lo deniega; el agente recibe `reason` como resultado de la herramienta.
pub fn deny(request: &str, reason: &str) -> String {
    respond(request, json!({ "behavior": "deny", "message": reason }))
}

fn respond(request: &str, body: Value) -> String {
    json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": request, "response": body },
    })
    .to_string()
}

fn refuse(request: &str) -> String {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "error",
            "request_id": request,
            "error": "Larviterm no admite esta petición en el Modo Manual.",
        },
    })
    .to_string()
}

/// Lo que sale de una línea de Claude Code.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Event(Event),
    /// Petición que la app no atiende: se contesta sola para no dejarlo esperando.
    Reply(String),
}

pub fn parse(line: &str) -> Vec<Incoming> {
    let Ok(v) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let event = |e| vec![Incoming::Event(e)];
    // Lo de los subagentes no forma parte de la conversación principal.
    if v["parent_tool_use_id"].is_string() {
        return Vec::new();
    }
    match v["type"].as_str().unwrap_or_default() {
        "assistant" => blocks(&v)
            .filter_map(|b| match b["type"].as_str()? {
                "text" => {
                    let text = b["text"].as_str()?.trim();
                    (!text.is_empty()).then(|| Event::Text(text.into()))
                }
                "tool_use" => Some(Event::Tool {
                    id: b["id"].as_str()?.into(),
                    name: b["name"].as_str()?.into(),
                    input: b["input"].clone(),
                }),
                _ => None,
            })
            .map(Incoming::Event)
            .collect(),
        "user" => blocks(&v)
            .filter(|b| b["type"] == "tool_result")
            .filter_map(|b| {
                Some(Incoming::Event(Event::ToolDone {
                    id: b["tool_use_id"].as_str()?.into(),
                    error: b["is_error"].as_bool().unwrap_or(false),
                    text: text_of(&b["content"]),
                }))
            })
            .collect(),
        "system" if v["subtype"] == "init" => event(Event::Started {
            session: v["session_id"].as_str().unwrap_or_default().into(),
            model: v["model"].as_str().unwrap_or_default().into(),
        }),
        "result" => {
            let failed = v["is_error"].as_bool().unwrap_or(false)
                || v["subtype"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("error"));
            let reason = v["result"]
                .as_str()
                .filter(|r| !r.trim().is_empty())
                .map(String::from)
                .or_else(|| {
                    v["errors"]
                        .as_array()
                        .and_then(|e| e.first()?.as_str().map(String::from))
                })
                .or_else(|| v["subtype"].as_str().map(String::from));
            event(Event::TurnEnd {
                error: failed.then(|| reason.unwrap_or_default()),
            })
        }
        "control_request" => {
            let id = v["request_id"].as_str().unwrap_or_default();
            let r = &v["request"];
            match r["subtype"].as_str() {
                Some("can_use_tool") => event(Event::Permission {
                    request: id.into(),
                    tool: r["tool_name"].as_str().unwrap_or_default().into(),
                    tool_use: r["tool_use_id"].as_str().unwrap_or_default().into(),
                    input: r["input"].clone(),
                }),
                // Diálogos propios de su interfaz: hay que decir que no se muestran.
                Some("request_user_dialog") => vec![Incoming::Reply(respond(
                    id,
                    json!({ "behavior": "cancelled" }),
                ))],
                _ => vec![Incoming::Reply(refuse(id))],
            }
        }
        "control_cancel_request" => event(Event::Withdrawn {
            request: v["request_id"].as_str().unwrap_or_default().into(),
        }),
        "control_response" => {
            let r = &v["response"];
            let id = r["request_id"].as_str().unwrap_or_default();
            if r["subtype"] == "error" {
                let text = r["error"].as_str().unwrap_or("error desconocido");
                return event(Event::Failed(text.into()));
            }
            if id != INIT {
                return Vec::new();
            }
            let models = r["response"]["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let value = m["value"].as_str()?;
                    Some(Model {
                        value: value.into(),
                        // El único nombre que no es de un modelo.
                        name: if value == "default" {
                            "Predeterminado".into()
                        } else {
                            m["displayName"].as_str().unwrap_or(value).into()
                        },
                        description: m["description"].as_str().unwrap_or_default().into(),
                        more: m["overflow"].as_bool().unwrap_or(false),
                    })
                })
                .collect();
            event(Event::Ready { models })
        }
        _ => Vec::new(),
    }
}

fn blocks(v: &Value) -> impl Iterator<Item = &Value> {
    v["message"]["content"].as_array().into_iter().flatten()
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(line: &str) -> Vec<Event> {
        parse(line)
            .into_iter()
            .filter_map(|i| match i {
                Incoming::Event(e) => Some(e),
                Incoming::Reply(_) => None,
            })
            .collect()
    }

    #[test]
    fn permissions_are_always_asked() {
        let a = args(Some("sonnet"), Some("s1"));
        let pair = |k: &str, v: &str| a.windows(2).any(|w| w == [k, v]);
        assert!(pair("--permission-prompt-tool", "stdio"));
        assert!(pair("--permission-mode", "default"));
        assert!(pair("--tools", TOOLS));
        assert!(pair("--model", "sonnet"));
        assert!(pair("--resume", "s1"));
        assert!(a.contains(&"--restricted".into()));
        // Nada que escriba sin preguntar: ni terminal ni aprobaciones previas.
        assert!(!TOOLS.contains("Bash"));
        assert!(!READ_ONLY.contains("Edit") && !READ_ONLY.contains("Write"));
        assert!(!a.iter().any(|x| x.contains("bypass") || x == "acceptEdits"));
        let plain = args(Some("default"), None);
        assert!(!plain.contains(&"--model".into()) && !plain.contains(&"--resume".into()));
    }

    #[test]
    fn messages_are_single_json_lines() {
        let image = Attachment {
            name: "a.png".into(),
            media_type: "image/png",
            data: vec![1, 2, 3],
        };
        for line in [
            initialize(),
            user_message("hola\n«adiós»", &[]),
            user_message("mira\nesto", std::slice::from_ref(&image)),
            allow("r1", &json!({"a": 1})),
            deny("r2", "no"),
            set_model("m1", "haiku"),
            interrupt("i1"),
        ] {
            assert!(!line.contains('\n'), "{line}");
            serde_json::from_str::<Value>(&line).unwrap();
        }
        let v: Value = serde_json::from_str(&allow("r1", &json!({"x": 2}))).unwrap();
        assert_eq!(v["response"]["request_id"], "r1");
        assert_eq!(v["response"]["response"]["updatedInput"]["x"], 2);
        let v: Value = serde_json::from_str(&user_message("hola", &[])).unwrap();
        assert_eq!(v["message"]["content"], "hola");
        let v: Value =
            serde_json::from_str(&user_message("mira", std::slice::from_ref(&image))).unwrap();
        let content = &v["message"]["content"];
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["source"]["media_type"], "image/png");
        assert_eq!(content[0]["source"]["data"], "AQID");
        assert_eq!(content[1], json!({"type": "text", "text": "mira"}));
        // Solo la imagen: sin bloque de texto vacío.
        let v: Value = serde_json::from_str(&user_message("", &[image])).unwrap();
        assert_eq!(v["message"]["content"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn reads_a_real_conversation() {
        // Líneas recortadas de una sesión real de Claude Code 2.1.
        let lines = [
            r#"{"type":"system","subtype":"init","cwd":"/t","session_id":"s-1","tools":["Edit"],"model":"claude-haiku-5-5","permissionMode":"default"}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Voy a cambiar notas.txt."}]},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"/t/notas.txt","old_string":"a","new_string":"b"}}]},"parent_tool_use_id":null}"#,
            r#"{"type":"control_request","request_id":"r-9","request":{"subtype":"can_use_tool","tool_name":"Edit","input":{"file_path":"/t/notas.txt"},"tool_use_id":"t1","permission_suggestions":[]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"El usuario rechazó","is_error":true,"tool_use_id":"t1"}]},"parent_tool_use_id":null}"#,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Hecho"}"#,
            r#"{"type":"rate_limit_event","rate_limit_info":{}}"#,
        ];
        let all: Vec<Event> = lines.iter().flat_map(|l| events(l)).collect();
        assert_eq!(
            all,
            vec![
                Event::Started {
                    session: "s-1".into(),
                    model: "claude-haiku-5-5".into()
                },
                Event::Text("Voy a cambiar notas.txt.".into()),
                Event::Tool {
                    id: "t1".into(),
                    name: "Edit".into(),
                    input: json!({"file_path":"/t/notas.txt","old_string":"a","new_string":"b"}),
                },
                Event::Permission {
                    request: "r-9".into(),
                    tool: "Edit".into(),
                    tool_use: "t1".into(),
                    input: json!({"file_path":"/t/notas.txt"}),
                },
                Event::ToolDone {
                    id: "t1".into(),
                    error: true,
                    text: "El usuario rechazó".into()
                },
                Event::TurnEnd { error: None },
            ]
        );
    }

    #[test]
    fn models_come_with_the_initialize_answer() {
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"larviterm-init","response":{"models":[{"value":"default","displayName":"Default (recommended)","description":"Opus"},{"value":"haiku","displayName":"Haiku 5.5","description":"Rápido"},{"value":"claude-opus-4-6","displayName":"Opus 4.6","overflow":true}]}}}"#;
        let [Event::Ready { models }] = &events(line)[..] else {
            panic!("se esperaba Ready");
        };
        assert_eq!(models.len(), 3);
        assert_eq!(
            (models[1].value.as_str(), models[1].name.as_str()),
            ("haiku", "Haiku 5.5")
        );
        assert_eq!(models[0].name, "Predeterminado");
        assert!(models[2].more && !models[0].more);
        let other =
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"x"}}"#;
        assert!(events(other).is_empty());
        let failed = r#"{"type":"control_response","response":{"subtype":"error","request_id":"x","error":"modelo no válido"}}"#;
        assert_eq!(
            events(failed),
            vec![Event::Failed("modelo no válido".into())]
        );
    }

    #[test]
    fn unknown_requests_are_answered_at_once() {
        let line =
            r#"{"type":"control_request","request_id":"h1","request":{"subtype":"hook_callback"}}"#;
        let [Incoming::Reply(reply)] = &parse(line)[..] else {
            panic!("se esperaba una respuesta");
        };
        let v: Value = serde_json::from_str(reply).unwrap();
        assert_eq!(v["response"]["request_id"], "h1");
        assert_eq!(v["response"]["subtype"], "error");
        let dialog = r#"{"type":"control_request","request_id":"d1","request":{"subtype":"request_user_dialog","dialog_kind":"x","payload":{}}}"#;
        let [Incoming::Reply(reply)] = &parse(dialog)[..] else {
            panic!("se esperaba una respuesta");
        };
        assert!(reply.contains("cancelled"));
    }

    #[test]
    fn errors_and_noise() {
        let bad = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["sin conexión"]}"#;
        assert_eq!(
            events(bad),
            vec![Event::TurnEnd {
                error: Some("sin conexión".into())
            }]
        );
        let sub = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"de un subagente"}]},"parent_tool_use_id":"t5"}"#;
        assert!(events(sub).is_empty());
        assert!(parse("no es json").is_empty());
        let cancel = r#"{"type":"control_cancel_request","request_id":"r-9"}"#;
        assert_eq!(
            events(cancel),
            vec![Event::Withdrawn {
                request: "r-9".into()
            }]
        );
        let array = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","content":[{"type":"text","text":"uno"},{"type":"text","text":"dos"}]}]}}"#;
        assert_eq!(
            events(array),
            vec![Event::ToolDone {
                id: "t2".into(),
                error: false,
                text: "uno\ndos".into()
            }]
        );
    }
}
