use crate::models::Event;
use crate::normalize::{clean_text, normalize_category, text_indicates_free};
use reqwest::Client;
use serde::Deserialize;

const CKAN_SEARCH_URL: &str =
    "https://opendata-ajuntament.barcelona.cat/data/api/3/action/package_show";
const CKAN_DATASTORE_URL: &str =
    "https://opendata-ajuntament.barcelona.cat/data/api/3/action/datastore_search";

// Consultamos tanto la agenda diaria general como el catálogo específico de agenda cultural
const DATASET_IDS: &[&str] = &["agenda-diaria", "agenda-cultural"];

#[derive(Debug, Deserialize)]
struct PackageShowResponse {
    result: Option<PackageResult>,
}
#[derive(Debug, Deserialize)]
struct PackageResult {
    resources: Vec<PackageResource>,
}
#[derive(Debug, Deserialize)]
struct PackageResource {
    id: String,
    format: Option<String>,
    datastore_active: Option<bool>,
}
#[derive(Debug, Deserialize)]
struct DatastoreResponse {
    result: Option<DatastoreResult>,
}
#[derive(Debug, Deserialize)]
struct DatastoreResult {
    records: Vec<serde_json::Value>,
}

pub async fn fetch_opendata_bcn(client: &Client) -> Result<Vec<Event>, String> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut all_events = Vec::new();

    for dataset_id in DATASET_IDS {
        match fetch_dataset(client, dataset_id, &today).await {
            Ok(evs) => all_events.extend(evs),
            Err(e) => eprintln!("  Aviso Open Data BCN ({}): {}", dataset_id, e),
        }
    }

    if all_events.is_empty() {
        return Err("No se obtuvieron registros vigentes de Open Data BCN".to_string());
    }

    Ok(all_events)
}

async fn fetch_dataset(
    client: &Client,
    dataset_id: &str,
    today: &str,
) -> Result<Vec<Event>, String> {
    let pkg_resp: PackageShowResponse = client
        .get(CKAN_SEARCH_URL)
        .query(&[("id", dataset_id)])
        .send()
        .await
        .map_err(|e| format!("Error catálogo BCN: {}", e))?
        .error_for_status()
        .map_err(|e| format!("HTTP inválido BCN: {}", e))?
        .json()
        .await
        .map_err(|e| format!("Error JSON catálogo BCN: {}", e))?;

    let resources = pkg_resp
        .result
        .map(|r| r.resources)
        .ok_or_else(|| format!("No se encontró '{}' en Open Data BCN", dataset_id))?;

    let resource_id = resources
        .iter()
        .find(|r| r.datastore_active.unwrap_or(false))
        .or_else(|| {
            resources.iter().find(|r| {
                r.format
                    .as_deref()
                    .map(|f| f.eq_ignore_ascii_case("JSON") || f.eq_ignore_ascii_case("CSV"))
                    .unwrap_or(false)
            })
        })
        .map(|r| r.id.clone())
        .ok_or_else(|| format!("No hay recurso activo en '{}'", dataset_id))?;

    let ds_resp: DatastoreResponse = client
        .get(CKAN_DATASTORE_URL)
        .query(&[("resource_id", resource_id.as_str()), ("limit", "500")])
        .send()
        .await
        .map_err(|e| format!("Error datastore BCN: {}", e))?
        .error_for_status()
        .map_err(|e| format!("HTTP inválido datastore: {}", e))?
        .json()
        .await
        .map_err(|e| format!("Error JSON registros: {}", e))?;

    let records = ds_resp.result.map(|r| r.records).unwrap_or_default();

    Ok(records
        .into_iter()
        .filter_map(|val| {
            let obj = val.as_object()?;
            let raw_title = pick_str(obj, &["name", "title", "titol", "denominacio"])?;
            let title = clean_text(&raw_title);
            if title.is_empty() {
                return None;
            }

            let start_date: String = pick_str(obj, &["start_date", "data_inici", "date"])?
                .chars()
                .take(10)
                .collect();
            if start_date.len() < 10 {
                return None;
            }

            let end_date = pick_str(obj, &["end_date", "data_fi"])
                .map(|d| d.chars().take(10).collect::<String>())
                .filter(|d| d.len() == 10);

            // Descarta eventos ya finalizados o fichas permanentes antiguas sin fecha de fin
            match end_date.as_deref() {
                Some(end) if end < today => return None,
                None if start_date.as_str() < today => return None,
                _ => {}
            }

            if start_date.as_str() < "2026-01-01" {
                if let Some(ref end) = end_date {
                    if end.as_str() > "2027-12-31" {
                        return None;
                    }
                }
            }

            let institution = pick_str(obj, &["institution_name", "equipament", "espai", "place"])
                .map(|s| clean_text(&s))
                .filter(|s| !s.is_empty());
            let road = pick_str(obj, &["addresses_road_name"])
                .map(|s| clean_text(&s))
                .filter(|s| !s.is_empty());
            let district = pick_str(obj, &["addresses_district_name"])
                .map(|s| clean_text(&s))
                .filter(|s| !s.is_empty());

            let venue = match (institution, road, district) {
                (Some(inst), _, Some(dist)) if !inst.contains(&dist) => {
                    Some(format!("{} ({})", inst, dist))
                }
                (Some(inst), _, _) => Some(inst),
                (None, Some(r), Some(dist)) => Some(format!("{} ({})", r, dist)),
                (None, Some(r), None) => Some(r),
                (None, None, Some(dist)) => Some(dist),
                (None, None, None) => None,
            };

            let raw_cat = pick_str(
                obj,
                &[
                    "secondary_filters_name",
                    "secondary_filters_fullpath",
                    "categoria",
                    "category",
                ],
            );
            let category = Some(normalize_category(raw_cat.as_deref(), &title));

            let url = pick_str(obj, &["url", "enllac", "web", "values_value"])
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"));

            let id_raw = pick_str(obj, &["register_id", "id", "_id"])
                .map(|s| clean_text(&s))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{}_{}", title, start_date));

            let is_free = pick_str(obj, &["free", "gratuita", "preu", "timetable"])
                .map(|s| text_indicates_free(&s))
                .unwrap_or(false);

            Some(Event {
                id: format!("bcn_{}", id_raw),
                title,
                start_date,
                end_date,
                municipality: "Barcelona".to_string(),
                venue,
                category,
                is_free,
                url,
                source: "opendata_bcn".to_string(),
            })
        })
        .collect())
}

fn pick_str(obj: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = obj.get(*k) {
            if let Some(s) = v.as_str() {
                let t = s.trim_matches('\u{feff}').trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            } else if v.is_number() {
                return Some(v.to_string());
            }
        }
    }
    None
}
