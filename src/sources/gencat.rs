use crate::models::Event;
use crate::normalize::{clean_text, normalize_barcelones_municipality, normalize_category};
use reqwest::Client;
use serde::Deserialize;

const GENCAT_URL: &str = "https://analisi.transparenciacatalunya.cat/resource/rhpv-yr4f.json";

#[derive(Debug, Deserialize)]
struct GencatRawEvent {
    codi: Option<String>,
    denominaci: Option<String>,
    data_inici: Option<String>,
    data_fi: Option<String>,
    comarca_i_municipi: Option<String>,
    municipi: Option<String>,
    espai: Option<String>,
    tags_categor_es: Option<String>,
    gratuita: Option<String>,
    linkbotoentrades: Option<String>,
    enlla_os: Option<String>,
}

pub async fn fetch_gencat(client: &Client) -> Result<Vec<Event>, reqwest::Error> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let where_clause = format!(
        "comarca = 'agenda:ubicacions/barcelona/barcelones' AND data_fi >= '{}T00:00:00'",
        today
    );

    let raw_events: Vec<GencatRawEvent> = client
        .get(GENCAT_URL)
        .query(&[
            ("$where", where_clause.as_str()),
            ("$order", "data_inici ASC"),
            ("$limit", "1000"),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let events = raw_events
        .into_iter()
        .filter_map(|raw| {
            let title = clean_text(raw.denominaci.as_deref()?);
            if title.is_empty() {
                return None;
            }
            let start_raw = raw.data_inici?;
            let start_date = start_raw.chars().take(10).collect::<String>();
            let end_date = raw
                .data_fi
                .map(|d| d.chars().take(10).collect::<String>())
                .filter(|d| !d.is_empty());

            // Evita fichas permanentes antiguas con fechas de fin ficticias (p. ej. año 2099/9999)
            if start_date.as_str() < "2026-01-01" {
                if let Some(ref end) = end_date {
                    if end.as_str() > "2027-12-31" {
                        return None;
                    }
                }
            }

            let loc_str = raw.municipi.as_deref().or(raw.comarca_i_municipi.as_deref());
            let municipality = loc_str
                .and_then(|s| s.split('/').last())
                .and_then(normalize_barcelones_municipality)
                .unwrap_or_else(|| "Barcelona".to_string());

            let raw_cat = raw.tags_categor_es.as_deref().map(|tags| {
                tags.split(',')
                    .filter_map(|c| c.split('/').last())
                    .map(|c| c.replace('-', " "))
                    .collect::<Vec<_>>()
                    .join(", ")
            });
            let category = Some(normalize_category(raw_cat.as_deref(), &title));

            let is_free = raw
                .gratuita
                .as_deref()
                .map(|g| g.trim().to_lowercase().starts_with('s'))
                .unwrap_or(false);

            let url = raw
                .enlla_os
                .and_then(|u| first_valid_url(&u))
                .or_else(|| raw.linkbotoentrades.and_then(|u| first_valid_url(&u)));

            let venue = raw
                .espai
                .as_deref()
                .map(clean_text)
                .filter(|v| !v.is_empty());

            let id = format!(
                "gencat_{}",
                raw.codi
                    .map(|c| clean_text(&c))
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| format!("{}_{}", title, start_date))
            );

            Some(Event {
                id,
                title,
                start_date,
                end_date,
                municipality,
                venue,
                category,
                is_free,
                url,
                source: "gencat".to_string(),
            })
        })
        .collect();

    Ok(events)
}

fn first_valid_url(raw: &str) -> Option<String> {
    for part in raw.split(|c: char| c == ',' || c.is_whitespace()) {
        let t = part.trim();
        if t.starts_with("http://") || t.starts_with("https://") {
            return Some(t.to_string());
        }
    }
    None
}
