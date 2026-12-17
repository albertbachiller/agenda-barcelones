use crate::models::Event;
use crate::normalize::{
    clean_text, normalize_barcelones_municipality, normalize_category, text_indicates_free,
};
use reqwest::Client;
use std::io::BufReader;

// Añade aquí las URLs públicas .ics que quieras seguir: ("URL", "Municipio")
const ICAL_FEEDS: &[(&str, &str)] = &[
    // ("https://ejemplo.org/calendario.ics", "Barcelona"),
];

pub async fn fetch_ical(client: &Client) -> Vec<Event> {
    let mut events = Vec::new();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();

    for (url, default_city) in ICAL_FEEDS {
        let resp = match client.get(*url).send().await {
            Ok(r) if r.status().is_success() => r,
            _ => {
                eprintln!("Aviso: no se pudo leer el calendario iCal: {}", url);
                continue;
            }
        };

        let body = match resp.text().await {
            Ok(t) => t,
            Err(_) => continue,
        };

        let reader = ical::IcalParser::new(BufReader::new(body.as_bytes()));
        for calendar in reader.flatten() {
            for ev in calendar.events {
                let mut title = None;
                let mut start_date = None;
                let mut end_date = None;
                let mut venue = None;
                let mut link = None;
                let mut uid = None;
                let mut description = None;
                let mut categories = None;

                for prop in ev.properties {
                    match prop.name.as_str() {
                        "SUMMARY" => title = prop.value,
                        "DTSTART" => start_date = prop.value.map(|v| parse_ical_date(&v)),
                        "DTEND" => end_date = prop.value.map(|v| parse_ical_date(&v)),
                        "LOCATION" => venue = prop.value,
                        "URL" => link = prop.value,
                        "UID" => uid = prop.value,
                        "DESCRIPTION" => description = prop.value,
                        "CATEGORIES" => categories = prop.value,
                        _ => {}
                    }
                }

                let Some(title) = title.map(|t| clean_text(&t)).filter(|t| !t.is_empty()) else {
                    continue;
                };
                let start = start_date.unwrap_or_else(|| today.clone());
                if let Some(ref end) = end_date {
                    if end < &today {
                        continue;
                    }
                } else if start < today {
                    continue;
                }

                let municipality = normalize_barcelones_municipality(default_city)
                    .unwrap_or_else(|| (*default_city).to_string());
                let venue = venue.map(|v| clean_text(&v)).filter(|v| !v.is_empty());
                let category = Some(normalize_category(categories.as_deref(), &title));
                let is_free = description
                    .as_deref()
                    .map(text_indicates_free)
                    .unwrap_or(false)
                    || text_indicates_free(&title);

                let id = format!(
                    "ical_{}",
                    uid.unwrap_or_else(|| format!("{}_{}", title, start))
                );

                events.push(Event {
                    id,
                    title,
                    start_date: start,
                    end_date,
                    municipality,
                    venue,
                    category,
                    is_free,
                    url: link,
                    source: "ical".to_string(),
                });
            }
        }
    }

    events
}

fn parse_ical_date(raw: &str) -> String {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 8 {
        format!("{}-{}-{}", &digits[0..4], &digits[4..6], &digits[6..8])
    } else {
        raw.to_string()
    }
}
