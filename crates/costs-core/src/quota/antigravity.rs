//! Antigravity (CLI do Google). Fonte principal: `agy -p /usage` (modo plan, zero
//! turnos, login do próprio `agy`), consultada a cada refresh. Sem o CLI, cai na
//! quota que o statusline do ai-standards grava no cache (`antigravity-payload.json`),
//! que só muda quando o Antigravity renderiza o statusline. Os buckets vêm por
//! família de modelo: `gemini-*` para Gemini e `3p-*` para Claude/GPT de terceiros;
//! com as duas presentes, os rótulos ganham o prefixo da família.

use serde_json::{Map, Value};

use super::creds::{Ctx, Failure};
use super::entry::Partial;
use super::norm::{num, to_epoch, window};

/// Gravado (atômico) pelo `ai-usage` quando o Antigravity renderiza o statusline.
const PAYLOAD_FILE: &str = "antigravity-payload.json";

/// Com o CLI instalado mas falhando, o payload só substitui a cota se for recente: um
/// payload velho trocaria o último dado bom do cache por uma leitura de semanas atrás.
const PAYLOAD_FRESH_S: i64 = 3600;

pub fn fetch(ctx: &Ctx) -> Result<Partial, Failure> {
    let cli = ctx.env.antigravity_usage().map(|out| match out {
        Ok(raw) => from_cli(&raw, ctx.now),
        Err(_) => Err(Failure::Http),
    });
    match cli {
        // sem o CLI, o payload do statusline é a única fonte
        None => from_payload(ctx),
        Some(Ok(partial)) => Ok(partial),
        Some(Err(e)) => from_payload(ctx)
            .ok()
            .filter(|p| p.data_at.is_some_and(|t| ctx.now - t <= PAYLOAD_FRESH_S))
            .ok_or(e),
    }
}

/// Saída JSON de `agy -p /usage`. Recusa qualquer resposta que tenha gasto turnos ou
/// tokens: o `/usage` deixou de ser local e não deve virar um prompt pago.
fn from_cli(raw: &str, now: i64) -> Result<Partial, Failure> {
    let v: Value = serde_json::from_str(raw).map_err(|_| Failure::Parse)?;
    let free = v.get("status").and_then(Value::as_str) == Some("SUCCESS")
        && v.get("num_turns").and_then(Value::as_i64) == Some(0)
        && v.pointer("/usage/total_tokens").and_then(Value::as_i64) == Some(0);
    if !free {
        return Err(Failure::Parse);
    }
    let mut quota = Map::new();
    let groups = v.pointer("/command/data/groups").and_then(Value::as_array);
    for bucket in groups
        .into_iter()
        .flatten()
        .filter_map(|g| g.get("buckets")?.as_array())
        .flatten()
    {
        if let Some(id) = bucket.get("id").and_then(Value::as_str) {
            quota.insert(id.to_owned(), bucket.clone());
        }
    }
    let mut partial = parse(&serde_json::json!({ "quota": quota }), now).ok_or(Failure::Parse)?;
    // o CLI não informa o plano: mantém o que o statusline gravou antes
    partial.plan = None;
    Ok(partial)
}

fn from_payload(ctx: &Ctx) -> Result<Partial, Failure> {
    let path = ctx.cache_dir.join(PAYLOAD_FILE);
    let raw = std::fs::read_to_string(&path).map_err(|_| Failure::NoCred)?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| Failure::Parse)?;
    let mut partial = parse(&v, ctx.now).ok_or(Failure::Parse)?;
    // o payload é do último render do statusline, não de agora
    // gravado durante a consulta (mtime depois do `now`) ainda é dado de agora
    partial.data_at = observed_at(&path).map(|t| t.min(ctx.now));
    Ok(partial)
}

fn observed_at(path: &std::path::Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let secs = modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    i64::try_from(secs).ok()
}

/// Prefixo curto da família (o rótulo de janela é truncado em 8 caracteres).
fn family_of(key: &str) -> &'static str {
    match key.split(['-', '_']).next().unwrap_or(key) {
        "gemini" => "gem",
        other if other.eq_ignore_ascii_case("3p") => "3p",
        _ => "ag",
    }
}

fn label_of(key: &str) -> String {
    let k = key.to_ascii_lowercase();
    if k.contains("week") {
        "sem".into()
    } else if k.contains("day") || k.contains("daily") {
        "dia".into()
    } else if k.contains("5h") || k.contains("five") {
        "5h".into()
    } else if k.contains("month") {
        "mês".into()
    } else {
        key.chars().take(8).collect()
    }
}

/// Janela sem uso vem com `reset_time` na época zero (1970): sem reset conhecido.
fn bucket_reset(x: &Value, now: i64) -> Option<i64> {
    x.get("reset_time")
        .and_then(to_epoch)
        .or_else(|| x.get("reset_in_seconds").and_then(Value::as_i64).map(|s| now + s))
        .filter(|t| *t > 0)
}

fn plan_tier(v: &Value) -> Option<String> {
    v.get("plan_tier")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| p.chars().take(32).collect())
}

pub fn parse(v: &Value, now: i64) -> Option<Partial> {
    let quota = v.get("quota")?.as_object()?;
    let buckets: Vec<(&str, &Value)> = quota
        .iter()
        .filter(|(_, x)| x.get("remaining_fraction").is_some_and(|f| num(f).is_some()))
        .map(|(k, x)| (k.as_str(), x))
        .collect();
    if buckets.is_empty() {
        return None;
    }
    let mixed = buckets
        .iter()
        .map(|(k, _)| family_of(k))
        .collect::<std::collections::HashSet<_>>()
        .len()
        > 1;
    let windows: Vec<_> = buckets
        .iter()
        .filter_map(|(k, x)| {
            let remaining = num(x.get("remaining_fraction")?)? * 100.0;
            let label = if mixed {
                format!("{} {}", family_of(k), label_of(k))
            } else {
                label_of(k)
            };
            Some(window(&label, Some(remaining), bucket_reset(x, now)))
        })
        .collect();
    (!windows.is_empty()).then(|| Partial {
        plan: Some(plan_tier(v)),
        windows: Some(windows),
        balance: None,
        ..Partial::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::testutil::*;
    use serde_json::json;

    const PAYLOAD: &str = r#"{"quota":{
        "gemini-weekly-limit":{"remaining_fraction":0.4,"reset_time":"2026-10-30T00:00:00Z"},
        "3p-weekly-limit":{"remaining_fraction":0.9,"reset_in_seconds":3600}},
        "plan_tier":"pro","model":{"id":"gemini-3-pro-preview"},"email":"x@y.z"}"#;

    #[test]
    fn both_families_show_prefixed_labels() {
        let v: Value = serde_json::from_str(PAYLOAD).unwrap();
        let p = parse(&v, 1_000).unwrap();
        let w = p.windows.unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].label, "gem sem");
        assert_eq!(w[0].remaining_pct, Some(40));
        assert_eq!(w[1].label, "3p sem");
        assert_eq!(w[1].remaining_pct, Some(90));
        assert_eq!(w[1].resets_at, Some(1_000 + 3_600));
        assert_eq!(p.plan, Some(Some("pro".into())));
    }

    #[test]
    fn single_family_has_no_prefix() {
        let v = json!({"quota": {"gemini-weekly-limit": {"remaining_fraction": 0.5}}});
        let p = parse(&v, 0).unwrap();
        assert_eq!(p.windows.unwrap()[0].label, "sem");
    }

    #[test]
    fn empty_or_missing_quota_is_parse_error() {
        assert!(parse(&json!({}), 0).is_none());
        assert!(parse(&json!({"quota": {"x": {}}}), 0).is_none());
    }

    #[test]
    fn fetch_reads_payload_from_cache_dir() {
        let t = Fixture::new();
        let dir = t.cache_dir();
        std::fs::write(dir.join(PAYLOAD_FILE), PAYLOAD).unwrap();
        let e = t.run("antigravity", &FakeHttp::new());
        assert!(e.ok, "{e:?}");
        assert_eq!(e.plan.as_deref(), Some("pro"));
        assert_eq!(e.windows.len(), 2);
    }

    #[test]
    fn missing_payload_is_nocred() {
        let t = Fixture::new();
        let e = t.run("antigravity", &FakeHttp::new());
        assert_eq!(e.error.as_deref(), Some("nocred"));
    }

    /// Forma real de `agy -p /usage --output-format json` (1.5.x).
    fn cli_json(turns: i64, tokens: i64) -> String {
        json!({
            "status": "SUCCESS", "num_turns": turns, "usage": {"total_tokens": tokens},
            "command": {"name": "usage", "data": {"groups": [
                {"name": "Gemini Models", "buckets": [
                    {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.2587,
                     "reset_time": "2026-12-03T11:23:19Z"}]},
                {"name": "Claude and GPT models", "buckets": [
                    {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 0.4966,
                     "reset_time": "2026-12-03T05:25:34Z"},
                    {"id": "3p-5h", "window": "5h", "remaining_fraction": 1,
                     "reset_time": "1970-01-01T00:00:00Z"}]}]}}
        })
        .to_string()
    }

    /// Regressão: o payload do statusline parou em 30/out e a UI mostrava a cota velha.
    /// Com o CLI disponível, a cota é a de agora e não a do último render do statusline.
    #[test]
    fn cli_wins_over_stale_payload() {
        let t = Fixture::new();
        std::fs::write(t.cache_dir().join(PAYLOAD_FILE), PAYLOAD).unwrap();
        t.with_antigravity_cli(&cli_json(0, 0));
        let e = t.run("antigravity", &FakeHttp::new());
        assert!(e.ok, "{e:?}");
        assert_eq!(e.data_at, Some(t.now), "dado do CLI é de agora");
        let w: Vec<_> = e.windows.iter().map(|w| (w.label.as_str(), w.remaining_pct)).collect();
        assert_eq!(w, [("gem sem", Some(26)), ("3p sem", Some(50)), ("3p 5h", Some(100))]);
        assert_eq!(e.windows[2].resets_at, None, "época zero não é reset");
        assert!(e.windows[0].resets_at.is_some());
    }

    #[test]
    fn cli_that_spent_turns_or_tokens_is_refused() {
        for (turns, tokens) in [(1, 0), (0, 12)] {
            let t = Fixture::new();
            t.with_antigravity_cli(&cli_json(turns, tokens));
            assert_eq!(t.run("antigravity", &FakeHttp::new()).error.as_deref(), Some("parse"));
        }
    }

    #[test]
    fn bad_cli_output_falls_back_to_recent_payload() {
        let t = Fixture::new();
        write_payload_aged(&t, 600);
        t.with_antigravity_cli("not json");
        let e = t.run("antigravity", &FakeHttp::new());
        assert!(e.ok, "{e:?}");
        assert_eq!(e.plan.as_deref(), Some("pro"), "veio do payload");
    }

    fn write_payload_aged(t: &Fixture, age_s: u64) {
        let path = t.cache_dir().join(PAYLOAD_FILE);
        std::fs::write(&path, PAYLOAD).unwrap();
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.now as u64 - age_s);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    /// Regressão (review do PR público #15): com o `agy` lento, o fallback trocava a cota
    /// boa do cache pelo payload de um mês atrás. CLI falhou + payload velho → erro
    /// transitório e o último dado bom fica.
    #[test]
    fn cli_failure_with_stale_payload_keeps_last_good() {
        let t = Fixture::new();
        t.with_antigravity_cli(&cli_json(0, 0));
        assert!(t.run("antigravity", &FakeHttp::new()).ok);
        write_payload_aged(&t, 30 * 86_400);
        t.with_antigravity_cli_failure();
        let e = t.run("antigravity", &FakeHttp::new());
        assert_eq!(e.error.as_deref(), Some("http"));
        let w: Vec<_> = e.windows.iter().map(|w| w.remaining_pct).collect();
        assert_eq!(
            w,
            [Some(26), Some(50), Some(100)],
            "último dado bom do CLI, não o payload"
        );
    }

    /// Regressão (review do PR público #15): o statusline gravou o payload enquanto o
    /// `agy` rodava e falhava (mtime depois do `now` capturado antes da consulta); o
    /// `data_at` era descartado e o payload recém-escrito era recusado como velho.
    #[test]
    fn cli_failure_with_payload_written_during_the_query_uses_it() {
        let t = Fixture::new();
        let path = t.cache_dir().join(PAYLOAD_FILE);
        std::fs::write(&path, PAYLOAD).unwrap();
        let later = std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.now as u64 + 3);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        t.with_antigravity_cli_failure();
        let e = t.run("antigravity", &FakeHttp::new());
        assert!(e.ok, "{e:?}");
        assert_eq!(e.data_at, Some(t.now), "mtime no futuro é limitado ao now");
    }

    #[test]
    fn cli_failure_with_recent_payload_uses_it() {
        let t = Fixture::new();
        write_payload_aged(&t, 600);
        t.with_antigravity_cli_failure();
        let e = t.run("antigravity", &FakeHttp::new());
        assert!(e.ok, "{e:?}");
        assert_eq!(e.plan.as_deref(), Some("pro"));
    }

    #[test]
    fn cli_without_buckets_is_parse_error() {
        let t = Fixture::new();
        t.with_antigravity_cli(r#"{"status":"SUCCESS","num_turns":0,"usage":{"total_tokens":0}}"#);
        assert_eq!(t.run("antigravity", &FakeHttp::new()).error.as_deref(), Some("parse"));
    }
}
