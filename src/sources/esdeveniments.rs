use crate::models::Event;
use crate::normalize::{
    clean_text, normalize_barcelones_municipality, normalize_category, text_indicates_free,
};
use reqwest::Client;
use serde::Deserialize;

const ESDEV_API_URL: &str = "https://www.esdeveniments.cat/api/events";

// Consultamos los 5 municipios explícitamente para garantizar cobertura completa fuera de Barcelona
const PLACES: &[(&str, &str, usize)] = &[
    ("barcelona", "Barcelona", 3),
    ("l-hospitalet-de-llobregat", "L'Hospitalet de Llobregat", 2),
    ("badalona", "Badalona", 2),
    ("santa-coloma-de-gramenet", "Santa Coloma de Gramenet", 2),
    ("sant-adria-de-besos", "Sant Adrià de Besòs", 2),
];

#[derive(Debug, Deserialize)]
struct EsdevPage {
    #[serde(default)]
    last: bool,
    #[serde(default)]
    content: Vec<EsdevEvent>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EsdevEvent {
    id: Option<String>,
    slug: Option<String>,
    title: Option<String>,
    url: Option<String>,
    description: Option<String>,
    start_date: Option<String>,
    end_date: Option<String>,
    location: Option<String>,
    #[serde(default)]
    categories: Vec<EsdevCategory>,
    city: Option<EsdevCity>,
}

#[derive(Debug, Deserialize)]
struct EsdevCategory {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct EsdevCity {
    name: Option<String>,
}

pub async fn fetch_esdeveniments(client: &Client) -> Result<Vec<Event>, String> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let mut all = Vec::new();

    for (place_slug, default_city, max_pages) in PLACES {
        for page in 0..*max_pages {
            let page_str = page.to_string();
            let resp = match client
                .get(ESDEV_API_URL)
                .query(&[
                    ("place", *place_slug),
                    ("page", page_str.as_str()),
                    ("size", "100"),
                ])
                .send()
                .await
            {
                Ok(r) => match r.error_for_status() {
                    Ok(ok) => ok,
                    Err(e) => {
                        eprintln!("  Aviso Esdeveniments.cat ({}): {}", place_slug, e);
                        break;
                    }
                },
                Err(e) => {
                    eprintln!("  Aviso red Esdeveniments.cat ({}): {}", place_slug, e);
                    break;
                }
            };

            let parsed: EsdevPage = match resp.json().await {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("  Aviso JSON Esdeveniments.cat ({}): {}", place_slug, e);
                    break;
                }
            };

            let is_last = parsed.last || parsed.content.is_empty();

            for ev in parsed.content {
                let Some(raw_title) = ev.title else { continue };
                let title = strip_city_hall_prefix(&clean_text(&raw_title));
                if title.is_empty() {
                    continue;
                }

                let Some(start_raw) = ev.start_date else { continue };
                let start_date: String = start_raw.chars().take(10).collect();
                let end_date = ev
                    .end_date
                    .map(|d| d.chars().take(10).collect::<String>())
                    .filter(|d| !d.is_empty());

                if let Some(ref end) = end_date {
                    if end < &today {
                        continue;
                    }
                } else if start_date < today {
                    continue;
                }

                let municipality = ev
                    .city
                    .as_ref()
                    .and_then(|c| c.name.as_deref())
                    .and_then(normalize_barcelones_municipality)
                    .unwrap_or_else(|| (*default_city).to_string());

                let venue = ev
                    .location
                    .as_deref()
                    .map(clean_text)
                    .filter(|s| !s.is_empty());

                let raw_cat = ev
                    .categories
                    .iter()
                    .filter_map(|c| c.name.as_deref())
                    .collect::<Vec<_>>()
                    .join(", ");
                let category = Some(normalize_category(
                    if raw_cat.is_empty() { None } else { Some(&raw_cat) },
                    &title,
                ));

                let is_free = ev
                    .description
                    .as_deref()
                    .map(text_indicates_free)
                    .unwrap_or(false)
                    || text_indicates_free(&title);

                let url = ev
                    .url
                    .as_deref()
                    .map(str::trim)
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                    .map(str::to_string)
                    .or_else(|| {
                        ev.slug
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| format!("https://www.esdeveniments.cat/{}", s.trim()))
                    });

                let id = format!(
                    "esdev_{}",
                    ev.id.unwrap_or_else(|| format!("{}_{}", title, start_date))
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
                    source: "esdeveniments".to_string(),
                });
            }

            if is_last {
                break;
            }
        }
    }

    Ok(all)
}

fn strip_city_hall_prefix(title: &str) -> String {
    const PREFIXES: &[&str] = &[
        "Ajuntament de Sant Adrià de Besòs ",
        "Ajuntament de Santa Coloma de Gramenet ",
        "Ajuntament de Badalona ",
        "Ajuntament de L'Hospitalet de Llobregat ",
        "Ajuntament de l'Hospitalet de Llobregat ",
        "Ajuntament de Barcelona ",
    ];
    for p in PREFIXES {
        if let Some(rest) = title.strip_prefix(p) {
            let trimmed = rest.trim_start_matches(|c: char| c == '-' || c == ':' || c.is_whitespace());
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    title.to_string()
}
