use crate::models::Event;
use crate::normalize::{
    clean_text, normalize_barcelones_municipality, normalize_category, text_indicates_free,
};
use reqwest::Client;
use serde::Deserialize;

const BARCELONES_INE: &[(&str, &str)] = &[
    ("08019", "Barcelona"),
    ("08101", "L'Hospitalet de Llobregat"),
    ("08015", "Badalona"),
    ("08245", "Santa Coloma de Gramenet"),
    ("08194", "Sant Adrià de Besòs"),
];

const CULTURAL_DATASETS: &[&str] = &[
    "actesbiblioteques_ca",
    "escenari",
    "actesmuseus",
    "actesparcs",
    "actesturisme_ca",
    "exposicions",
];

#[derive(Debug, Deserialize)]
struct DibaTypeResponse {
    #[serde(default)]
    datasets: Vec<DibaDataset>,
}

#[derive(Debug, Deserialize)]
struct DibaDataset {
    #[serde(default)]
    machinename: String,
    #[serde(default)]
    elements: Vec<DibaElement>,
}

#[derive(Debug, Deserialize)]
struct DibaElement {
    acte_id: Option<String>,
    titol: Option<String>,
    data_inici: Option<String>,
    data_fi: Option<String>,
    acte_organitzadors: Option<String>,
    acte_url: Option<String>,
    url_general: Option<String>,
    preu: Option<String>,
    #[serde(default)]
    tipus: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    grup_adreca: Option<DibaAdreca>,
    rel_municipis: Option<DibaMunicipi>,
}

#[derive(Debug, Deserialize)]
struct DibaAdreca {
    adreca_nom: Option<String>,
    adreca: Option<String>,
    municipi_nom: Option<String>,
}

#[derive(Debug, Deserialize)]
struct DibaMunicipi {
    municipi_nom: Option<String>,
}

pub async fn fetch_diba(client: &Client) -> Result<Vec<Event>, String> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut all = Vec::new();

    for (ine, fallback_city) in BARCELONES_INE {
        let url = format!(
            "https://do.diba.cat/api/tipus/acte/camp-rel_municipis/{}/camp-data_fi-greaterequal/date:now/ord-data_inici/asc/pag-ini/1/pag-fi/250/format/json",
            ine
        );

        let resp = match client.get(&url).send().await {
            Ok(r) => match r.error_for_status() {
                Ok(ok) => ok,
                Err(e) => {
                    eprintln!("  Aviso DIBA ({}): {}", fallback_city, e);
                    continue;
                }
            },
            Err(e) => {
                eprintln!("  Aviso red DIBA ({}): {}", fallback_city, e);
                continue;
            }
        };

        let parsed: DibaTypeResponse = match resp.json().await {
            Ok(p) => p,
            Err(e) => {
                eprintln!("  Aviso JSON DIBA ({}): {}", fallback_city, e);
                continue;
            }
        };

        for ds in parsed.datasets {
            if !CULTURAL_DATASETS.contains(&ds.machinename.as_str()) {
                continue;
            }

            for el in ds.elements {
                let Some(raw_title) = el.titol else { continue };
                let title = clean_text(&raw_title);
                if title.is_empty() {
                    continue;
                }

                let Some(start_date) = el.data_inici.as_deref().and_then(extract_valid_date) else {
                    continue;
                };
                let end_date = el.data_fi.as_deref().and_then(extract_valid_date);

                if let Some(ref end) = end_date {
                    if end < &today {
                        continue;
                    }
                } else if start_date < today {
                    continue;
                }

                // Descarta actividades permanentes multianuales iniciadas hace más de un año
                if start_date.as_str() < "2026-01-01" {
                    if let Some(ref end) = end_date {
                        if end.as_str() > "2027-12-31" {
                            continue;
                        }
                    }
                }

                let municipality = el
                    .rel_municipis
                    .as_ref()
                    .and_then(|m| m.municipi_nom.as_deref())
                    .or_else(|| {
                        el.grup_adreca
                            .as_ref()
                            .and_then(|a| a.municipi_nom.as_deref())
                    })
                    .and_then(normalize_barcelones_municipality)
                    .unwrap_or_else(|| (*fallback_city).to_string());

                let venue = el
                    .grup_adreca
                    .as_ref()
                    .and_then(|a| {
                        a.adreca_nom
                            .as_deref()
                            .map(clean_text)
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                a.adreca
                                    .as_deref()
                                    .map(clean_text)
                                    .filter(|s| !s.is_empty())
                            })
                    })
                    .or_else(|| {
                        el.acte_organitzadors
                            .as_deref()
                            .map(clean_text)
                            .filter(|s| !s.is_empty())
                    });

                let mut cat_hints = Vec::new();
                for t in &el.tipus {
                    let ct = clean_text(t);
                    if !ct.is_empty() {
                        cat_hints.push(ct);
                    }
                }
                for t in &el.tags {
                    let ct = clean_text(t);
                    if !ct.is_empty() {
                        cat_hints.push(ct);
                    }
                }
                if cat_hints.is_empty() {
                    cat_hints.push(dataset_default_hint(&ds.machinename).to_string());
                }
                let raw_cat = cat_hints.join(", ");
                let category = Some(normalize_category(Some(&raw_cat), &title));

                let preu_str = el.preu.as_deref().unwrap_or("").trim();
                let is_free = if preu_str.is_empty() {
                    // Las actividades de la Xarxa de Biblioteques Municipals sin precio indicado son gratuitas
                    ds.machinename == "actesbiblioteques_ca"
                } else {
                    text_indicates_free(preu_str)
                };

                let url = el
                    .acte_url
                    .as_deref()
                    .and_then(valid_http_url)
                    .or_else(|| el.url_general.as_deref().and_then(valid_http_url));

                let id = format!(
                    "diba_{}",
                    el.acte_id
                        .unwrap_or_else(|| format!("{}_{}", title, start_date))
                );

                all.push(Event {
                    id,
                    title,
                    start_date,
                    end_date,
                    municipality,
                    venue,
                    category,
                    is_free,
                    url,
                    source: "diba".to_string(),
                });
            }
        }
    }

    Ok(all)
}

fn dataset_default_hint(machinename: &str) -> &'static str {
    match machinename {
        "actesbiblioteques_ca" => "llibres i lectura",
        "escenari" => "escenari",
        "actesmuseus" => "museu",
        "actesparcs" => "natura parc",
        "exposicions" => "exposicio",
        _ => "",
    }
}

fn extract_valid_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() < 10 {
        return None;
    }
    let d: String = trimmed.chars().take(10).collect();
    let bytes = d.as_bytes();
    if bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && d[0..4]
            .parse::<u32>()
            .map(|y| (2000..=2100).contains(&y))
            .unwrap_or(false)
    {
        Some(d)
    } else {
        None
    }
}

fn valid_http_url(raw: &str) -> Option<String> {
    let t = raw.trim();
    if (t.starts_with("http://") || t.starts_with("https://")) && t[8..].contains('.') {
        Some(t.to_string())
    } else {
        None
    }
}
