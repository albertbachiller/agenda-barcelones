use crate::models::Event;
use crate::normalize::{clean_text, normalize_barcelones_municipality, normalize_category};
use reqwest::Client;
use serde::Deserialize;

const TM_URL: &str = "https://app.ticketmaster.com/discovery/v2/events.json";

#[derive(Debug, Deserialize)]
struct TmResponse {
    #[serde(rename = "_embedded")]
    embedded: Option<TmEmbedded>,
}

#[derive(Debug, Deserialize)]
struct TmEmbedded {
    #[serde(default)]
    events: Vec<TmEvent>,
}

#[derive(Debug, Deserialize)]
struct TmEvent {
    id: Option<String>,
    name: Option<String>,
    url: Option<String>,
    dates: Option<TmDates>,
    #[serde(default)]
    classifications: Vec<TmClassification>,
    #[serde(rename = "_embedded")]
    embedded: Option<TmEventEmbedded>,
}

#[derive(Debug, Deserialize)]
struct TmDates {
    start: Option<TmDatePoint>,
    end: Option<TmDatePoint>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TmDatePoint {
    local_date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TmClassification {
    segment: Option<TmNamed>,
    genre: Option<TmNamed>,
}

#[derive(Debug, Deserialize)]
struct TmNamed {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TmEventEmbedded {
    #[serde(default)]
    venues: Vec<TmVenue>,
}

#[derive(Debug, Deserialize)]
struct TmVenue {
    name: Option<String>,
    city: Option<TmNamed>,
}

/// Fuente opcional: se activa automáticamente si existe `TICKETMASTER_API_KEY` en el entorno.
pub async fn fetch_ticketmaster(client: &Client) -> Result<Option<Vec<Event>>, String> {
    let api_key = match std::env::var("TICKETMASTER_API_KEY") {
        Ok(k) if !k.trim().is_empty() => k.trim().to_string(),
        _ => return Ok(None),
    };

    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let start_dt = format!("{}T00:00:00Z", today);

    let resp = client
        .get(TM_URL)
        .query(&[
            ("apikey", api_key.as_str()),
            ("countryCode", "ES"),
            ("city", "Barcelona,L'Hospitalet de Llobregat,Badalona"),
            ("startDateTime", start_dt.as_str()),
            ("sort", "date,asc"),
            ("size", "150"),
        ])
        .send()
        .await
        .map_err(|e| format!("Error red Ticketmaster: {}", e))?
        .error_for_status()
        .map_err(|e| format!("HTTP inválido Ticketmaster: {}", e))?;

    let parsed: TmResponse = resp
        .json()
        .await
        .map_err(|e| format!("Error JSON Ticketmaster: {}", e))?;

    let raw_events = parsed.embedded.map(|e| e.events).unwrap_or_default();
    let mut out = Vec::new();

    for ev in raw_events {
        let Some(raw_title) = ev.name else { continue };
        let title = clean_text(&raw_title);
        if title.is_empty() {
            continue;
        }

        let Some(start_date) = ev
            .dates
            .as_ref()
            .and_then(|d| d.start.as_ref())
            .and_then(|s| s.local_date.clone())
        else {
            continue;
        };

        let end_date = ev
            .dates
            .as_ref()
            .and_then(|d| d.end.as_ref())
            .and_then(|e| e.local_date.clone());

        let first_venue = ev.embedded.as_ref().and_then(|e| e.venues.first());
        let municipality = first_venue
            .and_then(|v| v.city.as_ref())
            .and_then(|c| c.name.as_deref())
            .and_then(normalize_barcelones_municipality)
            .unwrap_or_else(|| "Barcelona".to_string());

        let venue = first_venue
            .and_then(|v| v.name.as_deref())
            .map(clean_text)
            .filter(|s| !s.is_empty());

        let raw_cat = ev
            .classifications
            .first()
            .map(|c| {
                let seg = c
                    .segment
                    .as_ref()
                    .and_then(|s| s.name.as_deref())
                    .unwrap_or("");
                let gen = c
                    .genre
                    .as_ref()
                    .and_then(|g| g.name.as_deref())
                    .unwrap_or("");
                map_tm_segment(seg, gen)
            })
            .unwrap_or("");

        let category = Some(normalize_category(
            if raw_cat.is_empty() { None } else { Some(raw_cat) },
            &title,
        ));

        let id = format!(
            "tm_{}",
            ev.id.unwrap_or_else(|| format!("{}_{}", title, start_date))
        );

        out.push(Event {
            id,
            title,
            start_date,
            end_date,
            municipality,
            venue,
            category,
            is_free: false,
            url: ev.url,
            source: "ticketmaster".to_string(),
        });
    }

    Ok(Some(out))
}

fn map_tm_segment<'a>(segment: &'a str, genre: &'a str) -> &'a str {
    let seg_lc = segment.to_ascii_lowercase();
    if seg_lc.contains("music") {
        "musica concert"
    } else if seg_lc.contains("arts") || seg_lc.contains("theatre") {
        "teatre arts esceniques"
    } else if seg_lc.contains("film") {
        "cinema"
    } else {
        genre
    }
}
