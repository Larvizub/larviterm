//! Consultas agregadas para el panel de estadísticas.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use rusqlite::{OptionalExtension, params};

use super::pricing::normalize_model;
use super::store::Store;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Range {
    Today,
    #[default]
    Week,
    Month,
    All,
}

impl Range {
    pub const ALL: [Range; 4] = [Range::Today, Range::Week, Range::Month, Range::All];

    pub fn label(self) -> &'static str {
        match self {
            Range::Today => "Hoy",
            Range::Week => "7 días",
            Range::Month => "30 días",
            Range::All => "Todo",
        }
    }

    fn days(self) -> Option<i64> {
        match self {
            Range::Today => Some(1),
            Range::Week => Some(7),
            Range::Month => Some(30),
            Range::All => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub range: Range,
    /// Identificador de agente; `None` = todos.
    pub agent: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub cost: f64,
    /// Tokens de modelos sin precio conocido (no incluidos en `cost`).
    pub unpriced_tokens: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub responses: u64,
    pub sessions: u64,
}

impl Totals {
    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    pub fn cache_hit(&self) -> Option<f64> {
        let prompt = self.input + self.cache_read + self.cache_write;
        (prompt > 0).then(|| self.cache_read as f64 / prompt as f64)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Slice {
    pub key: String,
    pub cost: f64,
    pub priced: bool,
    pub tokens: u64,
    pub responses: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    pub label: String,
    pub long_label: String,
    /// agente → (costo, tokens)
    pub by_agent: BTreeMap<String, (f64, u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionRow {
    pub agent: String,
    pub project: String,
    pub model: String,
    pub last_ms: i64,
    pub duration_ms: i64,
    pub tokens: u64,
    pub cost: f64,
    pub priced: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub filter: Filter,
    pub totals: Totals,
    pub previous: Option<Totals>,
    pub buckets: Vec<Bucket>,
    pub agents: Vec<Slice>,
    pub models: Vec<Slice>,
    pub projects: Vec<Slice>,
    pub tools: Vec<(String, u64)>,
    /// Respuestas por [día de la semana, lunes = 0][hora].
    pub heat: [[u32; 24]; 7],
    pub sessions: Vec<SessionRow>,
    /// Tiempo de ejecución observado dentro de Larviterm: agente → (abierto, activo) ms.
    pub runs: Vec<(String, i64, i64)>,
    pub today_cost: f64,
    pub today_tokens: u64,
    /// Tokens por hora de hoy, para la mini-gráfica de la barra lateral.
    pub today_hours: [u64; 24],
    /// Lo de hoy de cada agente, por su identificador.
    pub today_by_agent: BTreeMap<String, Today>,
}

/// Consumo de hoy de un agente.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Today {
    pub tokens: u64,
    /// Tokens por hora.
    pub hours: [u64; 24],
}

const TOKENS: &str = "(input+output+cache_read+cache_5m+cache_1h)";

fn local_midnight(date: NaiveDate) -> i64 {
    let naive: NaiveDateTime = date.and_hms_opt(0, 0, 0).unwrap();
    Local
        .from_local_datetime(&naive)
        .earliest()
        // Hora inexistente por cambio de horario: usa la siguiente válida.
        .or_else(|| {
            Local
                .from_local_datetime(&(naive + Duration::hours(1)))
                .earliest()
        })
        .map(|t| t.timestamp_millis())
        .unwrap_or_default()
}

fn local(ts_ms: i64) -> NaiveDateTime {
    Local
        .timestamp_millis_opt(ts_ms)
        .earliest()
        .map(|t| t.naive_local())
        .unwrap_or_default()
}

const MONTHS: [&str; 12] = [
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
];
const WEEKDAYS: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];

pub fn short_date(d: NaiveDate) -> String {
    format!("{} {}", d.day(), MONTHS[d.month0() as usize])
}

pub fn build(store: &Store, filter: &Filter, now_ms: i64) -> Result<Report> {
    let today = local(now_ms).date();
    let start = filter
        .range
        .days()
        .map(|d| local_midnight(today - Duration::days(d - 1)))
        .unwrap_or(0);
    let agent = filter.agent.as_deref();

    let mut report = Report {
        filter: filter.clone(),
        totals: totals(store, start, i64::MAX, agent)?,
        ..Default::default()
    };
    if let Some(days) = filter.range.days() {
        // Compara con el mismo tramo transcurrido del periodo anterior.
        let shift = Duration::days(days).num_milliseconds();
        report.previous = Some(totals(store, start - shift, now_ms - shift, agent)?);
    }

    report.agents = slices(store, "agent", start, agent, 12)?;
    report.models = slices(store, "model", start, agent, 8)?;
    report.projects = slices(store, "project", start, agent, 8)?;

    let mut rows: Vec<(i64, String, f64, u64)> = Vec::new();
    {
        let mut stmt = store.conn.prepare_cached(&format!(
            "SELECT ts, agent, COALESCE(cost,0), {TOKENS} FROM events
             WHERE ts>=?1 AND (?2 IS NULL OR agent=?2) ORDER BY ts"
        ))?;
        let mut q = stmt.query(params![start, agent])?;
        while let Some(r) = q.next()? {
            rows.push((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
        }
    }
    for (ts, ..) in &rows {
        let t = local(*ts);
        report.heat[t.weekday().num_days_from_monday() as usize][t.hour() as usize] += 1;
    }
    report.buckets = buckets(filter.range, today, &rows);

    {
        let mut stmt = store.conn.prepare_cached(
            "SELECT name, COUNT(*) c FROM tools WHERE ts>=?1 AND (?2 IS NULL OR agent=?2)
             GROUP BY name ORDER BY c DESC, name LIMIT 8",
        )?;
        let mut q = stmt.query(params![start, agent])?;
        while let Some(r) = q.next()? {
            report.tools.push((r.get(0)?, r.get(1)?));
        }
    }
    {
        // SQLite devuelve `model` y `project` de la fila con MAX(ts).
        let mut stmt = store.conn.prepare_cached(&format!(
            "SELECT agent, project, model, MAX(ts), MIN(ts), SUM({TOKENS}),
                    COALESCE(SUM(cost),0), COUNT(cost)
             FROM events WHERE ts>=?1 AND session<>'' AND (?2 IS NULL OR agent=?2)
             GROUP BY agent, session ORDER BY MAX(ts) DESC LIMIT 8"
        ))?;
        let mut q = stmt.query(params![start, agent])?;
        while let Some(r) = q.next()? {
            let (last, first): (i64, i64) = (r.get(3)?, r.get(4)?);
            report.sessions.push(SessionRow {
                agent: r.get(0)?,
                project: r.get(1)?,
                model: r.get(2)?,
                last_ms: last,
                duration_ms: last - first,
                tokens: r.get(5)?,
                cost: r.get(6)?,
                priced: r.get::<_, i64>(7)? > 0,
            });
        }
    }
    {
        let mut stmt = store.conn.prepare_cached(
            "SELECT agent, SUM(ended-started), SUM(busy_ms) FROM runs
             WHERE ended>=?1 AND (?2 IS NULL OR agent=?2) GROUP BY agent ORDER BY 2 DESC",
        )?;
        let mut q = stmt.query(params![start, agent])?;
        while let Some(r) = q.next()? {
            report.runs.push((r.get(0)?, r.get(1)?, r.get(2)?));
        }
    }

    let midnight = local_midnight(today);
    let mut stmt = store.conn.prepare_cached(&format!(
        "SELECT ts, COALESCE(cost,0), {TOKENS}, agent FROM events WHERE ts>=?1"
    ))?;
    let mut q = stmt.query([midnight])?;
    while let Some(r) = q.next()? {
        let tokens: u64 = r.get(2)?;
        let hour = local(r.get(0)?).hour() as usize;
        report.today_cost += r.get::<_, f64>(1)?;
        report.today_tokens += tokens;
        report.today_hours[hour] += tokens;
        let agent = report.today_by_agent.entry(r.get(3)?).or_default();
        agent.tokens += tokens;
        agent.hours[hour] += tokens;
    }
    Ok(report)
}

fn totals(store: &Store, start: i64, end: i64, agent: Option<&str>) -> Result<Totals> {
    Ok(store
        .conn
        .prepare_cached(&format!(
            "SELECT COALESCE(SUM(cost),0),
                    COALESCE(SUM(CASE WHEN cost IS NULL THEN {TOKENS} ELSE 0 END),0),
                    COALESCE(SUM(input),0), COALESCE(SUM(output),0), COALESCE(SUM(cache_read),0),
                    COALESCE(SUM(cache_5m+cache_1h),0), COUNT(*),
                    COUNT(DISTINCT agent || session)
             FROM events WHERE ts>=?1 AND ts<?2 AND (?3 IS NULL OR agent=?3)"
        ))?
        .query_row(params![start, end, agent], |r| {
            Ok(Totals {
                cost: r.get(0)?,
                unpriced_tokens: r.get(1)?,
                input: r.get(2)?,
                output: r.get(3)?,
                cache_read: r.get(4)?,
                cache_write: r.get(5)?,
                responses: r.get(6)?,
                sessions: r.get(7)?,
            })
        })?)
}

fn slices(
    store: &Store,
    column: &'static str,
    start: i64,
    agent: Option<&str>,
    limit: usize,
) -> Result<Vec<Slice>> {
    // Un agente cambia de carpeta mientras trabaja: el proyecto de toda la sesión
    // es aquel donde empezó (SQLite toma `project` de la fila con MIN(ts)).
    let (source, key) = match column {
        "project" => (
            "events e LEFT JOIN (SELECT agent a, session s, project p, MIN(ts) FROM events
               WHERE session<>'' GROUP BY agent, session) f ON f.a=e.agent AND f.s=e.session",
            "COALESCE(f.p, e.project)",
        ),
        other => ("events", other),
    };
    let mut stmt = store.conn.prepare_cached(&format!(
        "SELECT {key} k, COALESCE(SUM(cost),0), COUNT(cost), SUM({TOKENS}), COUNT(*)
         FROM {source} WHERE ts>=?1 AND (?2 IS NULL OR agent=?2)
         GROUP BY k ORDER BY 2 DESC, 4 DESC"
    ))?;
    let mut all: Vec<Slice> = stmt
        .query_map(params![start, agent], |r| {
            Ok(Slice {
                key: r.get(0)?,
                cost: r.get(1)?,
                priced: r.get::<_, i64>(2)? > 0,
                tokens: r.get(3)?,
                responses: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    if all.len() > limit {
        let rest = all.split_off(limit - 1);
        let mut other = Slice {
            key: format!("Otros ({})", rest.len()),
            ..Default::default()
        };
        for s in rest {
            other.cost += s.cost;
            other.priced |= s.priced;
            other.tokens += s.tokens;
            other.responses += s.responses;
        }
        all.push(other);
    }
    Ok(all)
}

fn buckets(range: Range, today: NaiveDate, rows: &[(i64, String, f64, u64)]) -> Vec<Bucket> {
    let mut out: Vec<Bucket> = Vec::new();
    let index: Box<dyn Fn(NaiveDateTime) -> Option<usize>> = if range == Range::Today {
        for h in 0..24 {
            out.push(Bucket {
                label: format!("{h:02}"),
                long_label: format!("Hoy, {h:02}:00–{:02}:00", (h + 1) % 24),
                by_agent: BTreeMap::new(),
            });
        }
        Box::new(|t| Some(t.hour() as usize))
    } else {
        let first = match range.days() {
            Some(d) => today - Duration::days(d - 1),
            None => rows.first().map(|r| local(r.0).date()).unwrap_or(today),
        };
        let days = (today - first).num_days() + 1;
        // Con muchos días las barras dejan de leerse: agrupa por semanas.
        let step = if days > 120 { 7 } else { 1 };
        let mut d = first;
        while d <= today {
            out.push(Bucket {
                label: short_date(d),
                long_label: if step == 7 {
                    format!("Semana del {} {}", short_date(d), d.year())
                } else {
                    format!(
                        "{} {}",
                        WEEKDAYS[d.weekday().num_days_from_monday() as usize],
                        short_date(d)
                    )
                },
                by_agent: BTreeMap::new(),
            });
            d += Duration::days(step);
        }
        Box::new(move |t| usize::try_from((t.date() - first).num_days() / step).ok())
    };
    for (ts, agent, cost, tokens) in rows {
        if let Some(b) = index(local(*ts)).and_then(|i| out.get_mut(i)) {
            let e = b.by_agent.entry(agent.clone()).or_default();
            e.0 += cost;
            e.1 += tokens;
        }
    }
    out
}

/// Modelos de los registros sin ningún costo conocido, de más a menos tokens:
/// a los que el usuario puede querer ponerles precio.
pub fn unpriced_models(store: &Store) -> Result<Vec<(String, u64)>> {
    let mut stmt = store.conn.prepare_cached(&format!(
        "SELECT model, SUM({TOKENS}) FROM events WHERE model<>'' AND model NOT LIKE '<%'
         GROUP BY model HAVING COUNT(cost)=0 AND SUM({TOKENS})>0"
    ))?;
    let mut by: BTreeMap<String, u64> = BTreeMap::new();
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))? {
        let (model, tokens) = row?;
        *by.entry(normalize_model(&model).to_string()).or_default() += tokens;
    }
    let mut out: Vec<(String, u64)> = by.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(out)
}

/// Consumo de una sesión concreta, para la cabecera de su panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionUsage {
    pub tokens: u64,
    pub output: u64,
    pub cost: f64,
    pub priced: bool,
    pub responses: u64,
    pub model: String,
    /// Tamaño del último prompt: aproxima el contexto ocupado.
    pub context: u64,
    /// La conversación: la pedida o, si se buscó por carpeta, la última con
    /// actividad. Sirve para reanudarla.
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionKey {
    /// Sesión exacta conocida.
    Id(String),
    /// Aproximación: actividad de ese agente en la carpeta desde una hora.
    Project { cwd: String, since_ms: i64 },
}

pub fn session_usage(store: &Store, agent: &str, key: &SessionKey) -> Result<Option<SessionUsage>> {
    let (filter, a, b): (&str, String, i64) = match key {
        SessionKey::Id(id) => ("session=?2 AND ts>=?3", id.clone(), 0),
        SessionKey::Project { cwd, since_ms } => ("project=?2 AND ts>=?3", cwd.clone(), *since_ms),
    };
    let mut usage = store
        .conn
        .prepare_cached(&format!(
            "SELECT COALESCE(SUM({TOKENS}),0), COALESCE(SUM(output),0), COALESCE(SUM(cost),0),
                    COUNT(cost), COUNT(*) FROM events WHERE agent=?1 AND {filter}"
        ))?
        .query_row(params![agent, a, b], |r| {
            Ok(SessionUsage {
                tokens: r.get(0)?,
                output: r.get(1)?,
                cost: r.get(2)?,
                priced: r.get::<_, i64>(3)? > 0,
                responses: r.get(4)?,
                ..Default::default()
            })
        })?;
    if usage.responses == 0 {
        return Ok(None);
    }
    let mut stmt = store.conn.prepare_cached(&format!(
        "SELECT model, input+cache_read+cache_5m+cache_1h FROM events
         WHERE agent=?1 AND {filter} ORDER BY side ASC, ts DESC LIMIT 1"
    ))?;
    (usage.model, usage.context) =
        stmt.query_row(params![agent, a, b], |r| Ok((r.get(0)?, r.get(1)?)))?;
    usage.session = match key {
        SessionKey::Id(id) => Some(id.clone()),
        SessionKey::Project { .. } => store
            .conn
            .prepare_cached(&format!(
                "SELECT session FROM events WHERE agent=?1 AND {filter} AND session<>''
                 ORDER BY side ASC, ts DESC LIMIT 1"
            ))?
            .query_row(params![agent, a, b], |r| r.get(0))
            .optional()?,
    };
    Ok(Some(usage))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::pricing::{Modifiers, PriceTable, Tokens};
    use crate::usage::store::{ToolCall, UsageEvent};

    const HOUR: i64 = 3_600_000;

    fn noon() -> i64 {
        local_midnight(NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()) + 12 * HOUR
    }

    fn add(
        s: &Store,
        id: &str,
        agent: &'static str,
        model: &str,
        project: &str,
        ts: i64,
        out: u64,
    ) {
        s.upsert_event(
            &UsageEvent {
                id: id.into(),
                agent,
                session: format!("{agent}-{project}"),
                model: model.into(),
                project: project.into(),
                ts_ms: ts,
                tokens: Tokens {
                    output: out,
                    input: 10,
                    ..Default::default()
                },
                modifiers: Modifiers::default(),
                sidechain: false,
                recorded_cost: None,
            },
            &PriceTable::default(),
        )
        .unwrap();
    }

    fn sample() -> Store {
        let s = Store::in_memory();
        let n = noon();
        add(
            &s,
            "1",
            "claude",
            "claude-opus-5-5",
            "/a",
            n - HOUR,
            1_000_000,
        );
        add(
            &s,
            "2",
            "claude",
            "claude-opus-5-5",
            "/b",
            n - 25 * HOUR,
            500_000,
        );
        add(&s, "3", "codex", "gpt-x", "/a", n - 2 * HOUR, 300);
        add(
            &s,
            "4",
            "claude",
            "claude-opus-5-5",
            "/a",
            n - 8 * 24 * HOUR,
            250_000,
        );
        s
    }

    #[test]
    fn today_report() {
        let f = Filter {
            range: Range::Today,
            agent: None,
        };
        let r = build(&sample(), &f, noon()).unwrap();
        assert_eq!(r.totals.responses, 2);
        assert_eq!(r.totals.sessions, 2);
        assert!((r.totals.cost - (20.0 + 10.0 * 4.0 / 1e6)).abs() < 1e-9);
        assert_eq!(r.totals.unpriced_tokens, 310);
        assert_eq!(r.buckets.len(), 24);
        assert_eq!(r.buckets[11].by_agent["claude"].1, 1_000_010);
        assert_eq!(r.buckets[10].by_agent["codex"].1, 310);
        // ayer a las 11:00 entra en el tramo equivalente del día anterior
        assert_eq!(r.previous.unwrap().responses, 1);
        assert_eq!(r.today_tokens, 1_000_320);
        let (claude, codex) = (&r.today_by_agent["claude"], &r.today_by_agent["codex"]);
        assert_eq!((claude.tokens, codex.tokens), (1_000_010, 310));
        assert_eq!((claude.hours[11], codex.hours[10]), (1_000_010, 310));
    }

    #[test]
    fn week_report_and_previous_period() {
        let r = build(&sample(), &Filter::default(), noon()).unwrap();
        assert_eq!(r.buckets.len(), 7);
        assert_eq!(r.buckets[6].long_label, "lun 30 nov");
        assert_eq!(r.totals.responses, 3);
        assert_eq!(r.previous.unwrap().responses, 1);
        assert_eq!(r.agents[0].key, "claude");
        assert!(!r.agents[1].priced);
        assert_eq!(r.heat[0][11], 1); // lunes 11:00
        assert_eq!(r.heat[6][11], 1); // domingo 11:00
    }

    #[test]
    fn agent_filter() {
        let f = Filter {
            range: Range::All,
            agent: Some("codex".into()),
        };
        let r = build(&sample(), &f, noon()).unwrap();
        assert_eq!(r.totals.responses, 1);
        assert_eq!(r.models.len(), 1);
        // el resumen de hoy no depende del filtro
        assert_eq!(r.today_tokens, 1_000_320);
    }

    #[test]
    fn long_ranges_group_by_week() {
        let s = sample();
        add(
            &s,
            "9",
            "claude",
            "claude-opus-5-5",
            "/a",
            noon() - 200 * 24 * HOUR,
            1,
        );
        let f = Filter {
            range: Range::All,
            agent: None,
        };
        let r = build(&s, &f, noon()).unwrap();
        assert!(r.buckets.len() < 40);
        assert!(r.buckets[0].long_label.starts_with("Semana"));
        let total: u64 = r
            .buckets
            .iter()
            .flat_map(|b| b.by_agent.values())
            .map(|v| v.1)
            .sum();
        assert_eq!(total, r.totals.tokens());
    }

    #[test]
    fn models_without_price() {
        let s = Store::in_memory();
        add(&s, "1", "claude", "claude-opus-5-5", "/p", noon(), 100);
        add(&s, "2", "codex", "gpt-x", "/p", noon(), 50);
        add(&s, "3", "codex", "gpt-x-20250101", "/p", noon(), 50);
        add(&s, "4", "opencode", "local/llama", "/p", noon(), 500);
        add(&s, "5", "claude", "<synthetic>", "/p", noon(), 9);
        assert_eq!(
            unpriced_models(&s).unwrap(),
            [("llama".to_string(), 510), ("gpt-x".to_string(), 120)]
        );
    }

    #[test]
    fn slices_fold_the_tail() {
        let s = Store::in_memory();
        for i in 0..12 {
            add(
                &s,
                &i.to_string(),
                "claude",
                "claude-opus-5-5",
                &format!("/p{i}"),
                noon(),
                100 + i,
            );
        }
        let r = build(&s, &Filter::default(), noon()).unwrap();
        assert_eq!(r.projects.len(), 8);
        assert_eq!(r.projects[7].key, "Otros (5)");
        let total: u64 = r.projects.iter().map(|p| p.tokens).sum();
        assert_eq!(total, r.totals.tokens());
    }

    #[test]
    fn sessions_keep_the_project_they_started_in() {
        let s = Store::in_memory();
        for (i, project) in ["/repo", "/repo/dist", "/otra"].into_iter().enumerate() {
            let mut e = UsageEvent {
                id: i.to_string(),
                agent: "claude",
                session: "una".into(),
                model: "claude-opus-5-5".into(),
                project: project.into(),
                ts_ms: noon() + i as i64,
                tokens: Tokens {
                    output: 5,
                    ..Default::default()
                },
                modifiers: Modifiers::default(),
                sidechain: false,
                recorded_cost: None,
            };
            s.upsert_event(&e, &PriceTable::default()).unwrap();
            e.id = format!("x{i}");
            e.session = String::new();
            s.upsert_event(&e, &PriceTable::default()).unwrap();
        }
        let r = build(&s, &Filter::default(), noon()).unwrap();
        let repo = r.projects.iter().find(|p| p.key == "/repo").unwrap();
        // 3 de la sesión + 1 suelta; las sueltas conservan su carpeta.
        assert_eq!(repo.responses, 4);
        assert_eq!(r.projects.iter().map(|p| p.responses).sum::<u64>(), 6);
    }

    #[test]
    fn tools_and_live_session() {
        let s = sample();
        for i in 0..3 {
            s.insert_tool(&ToolCall {
                id: i.to_string(),
                agent: "claude",
                name: "Bash".into(),
                ts_ms: noon(),
            })
            .unwrap();
        }
        let r = build(&s, &Filter::default(), noon()).unwrap();
        assert_eq!(r.tools, vec![("Bash".to_string(), 3)]);
        let u = session_usage(&s, "claude", &SessionKey::Id("claude-/a".into()))
            .unwrap()
            .unwrap();
        assert_eq!((u.responses, u.context), (2, 10));
        let key = SessionKey::Project {
            cwd: "/a".into(),
            since_ms: noon() - 3 * HOUR,
        };
        let u = session_usage(&s, "codex", &key).unwrap().unwrap();
        assert_eq!((u.responses, u.session.as_deref()), (1, Some("codex-/a")));
        assert!(
            session_usage(&s, "claude", &SessionKey::Id("x".into()))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn empty_store_builds() {
        for range in Range::ALL {
            let f = Filter { range, agent: None };
            let r = build(&Store::in_memory(), &f, noon()).unwrap();
            assert_eq!(r.totals.tokens(), 0);
            assert!(r.totals.cache_hit().is_none());
        }
    }
}
