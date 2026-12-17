use crate::models::Event;
use crate::normalize::{
    clean_text, normalize_barcelones_municipality, normalize_category,
};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashSet;

const AMB_URL: &str = "https://opendata.amb.cat/activitats/search";

#[derive(Debug, Deserialize)]
struct AmbResponse {
    #[serde(default)]
    items: Vec<AmbItem>,
}

#[derive(Debug, Deserialize)]
struct AmbItem {
    #[serde(rename = "_id")]
    id: Option<String>,
    titol: Option<String>,
    detail_url: Option<String>,
    enllac_extern: Option<String>,
    tipus: Option<String>,
    #[serde(default)]
    tema: Vec<String>,
    data_rang: Option<AmbDataRang>,
    #[serde(default)]
    data_llistat: Vec<AmbDataLlistat>,
    #[serde(default)]
    on: Vec<AmbLocation>,
}

#[derive(Debug, Deserialize)]
struct AmbDataRang {
    data_rang_inici: Option<String>,
    data_rang_fi: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AmbDataLlistat {
    data_llistat_data: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AmbLocation {
    nom_ubicacio: Option<String>,
    municipi: Option<String>,
    espai_lloc: Option<String>,
}

pub async fn fetch_amb(client: &Client) -> Result<Vec<Event>, String> {
    let resp = client
        .get(AMB_URL)
        .send()
        .await
        .map_err(|e| format!("Error red AMB: {}", e))?
        .error_for_status()
        .map_err(|e| format!("HTTP inválido AMB: {}", e))?;

    let parsed: AmbResponse = resp
        .json()
        .await
        .map_err(|e| format!("Error JSON AMB: {}", e))?;

    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut events = Vec::new();

    for item in parsed.items {
        let Some(raw_title) = item.titol else { continue };
        let title = clean_text(&raw_title);
        if title.is_empty() {
            continue;
        }

        // Fechas concretas en data_llistat o rango en data_rang
        let mut upcoming_dates: Vec<String> = item
            .data_llistat
            .iter()
            .filter_map(|d| d.data_llistat_data.as_deref())
            .filter(|s| s.len() >= 10)
            .map(|s| s.chars().take(10).collect::<String>())
            .filter(|d| d >= &today)
            .collect();
        upcoming_dates.sort();
        upcoming_dates.dedup();

        let (start_date, end_date) = if let Some(first) = upcoming_dates.first() {
            let last = upcoming_dates.last().cloned();
            (first.clone(), last)
        } else if let Some(ref rang) = item.data_rang {
            let start = rang
                .data_rang_inici
                .as_deref()
                .filter(|s| s.len() >= 10)
                .map(|s| s.chars().take(10).collect::<String>());
            let end = rang
                .data_rang_fi
                .as_deref()
                .filter(|s| s.len() >= 10)
                .map(|s| s.chars().take(10).collect::<String>());

            match (start, end) {
                (Some(s), Some(e)) if e >= today => (s, Some(e)),
                (Some(s), None) if s >= today => (s, None),
                _ => continue,
            }
        } else {
            continue;
        };

        let mut cat_parts = Vec::new();
        if let Some(ref t) = item.tipus {
            let ct = clean_text(t);
            if !ct.is_empty() {
                cat_parts.push(ct);
            }
        }
        for t in &item.tema {
            let ct = clean_text(t);
            if !ct.is_empty() {
                cat_parts.push(ct);
            }
        }
        let raw_cat = cat_parts.join(", ");
        let category = Some(normalize_category(
            if raw_cat.is_empty() { None } else { Some(&raw_cat) },
            &title,
        ));

        let url = item
            .enllac_extern
            .as_deref()
            .map(str::trim)
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .map(str::to_string)
            .or_else(|| {
                item.detail_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                    .map(|u| u.replacen("http://", "https://", 1))
            });

        let base_id = item
            .id
            .unwrap_or_else(|| format!("{}_{}", title, start_date));

        // Emitimos un evento por cada municipio del Barcelonès donde tenga ubicación
        let mut seen_cities = HashSet::new();
        for loc in &item.on {
            let Some(raw_mun) = loc.municipi.as_deref() else {
                continue;
            };
            let Some(municipality) = normalize_barcelones_municipality(raw_mun) else {
                continue;
            };
            if !seen_cities.insert(municipality.clone()) {
                continue;
            }

            let venue = loc
                .nom_ubicacio
                .as_deref()
                .map(clean_text)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    loc.espai_lloc
                        .as_deref()
                        .map(clean_text)
                        .filter(|s| !s.is_empty())
                });

            events.push(Event {
                id: format!("amb_{}_{}", base_id, municipality),
                title: title.clone(),
                start_date: start_date.clone(),
                end_date: end_date.clone(),
                municipality,
                venue,
                category: category.clone(),
                is_free: true, // Actividades públicas de parques y playas metropolitanas AMB
                url: url.clone(),
                source: "amb".to_string(),
            });
        }
    }

    Ok(events)
}
