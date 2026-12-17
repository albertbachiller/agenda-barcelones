use crate::models::Event;
use crate::normalize::{
    clean_text, fold_ascii, normalize_barcelones_municipality, normalize_category,
    text_indicates_free,
};
use chrono::Datelike;
use reqwest::Client;
use serde::Deserialize;

/// Rastrea en paralelo la programación abierta de las principales salas de conciertos
/// de Barcelona y el circuito ASACC / Curtcircuit en el Barcelonès.
pub async fn fetch_salas_conciertos(client: &Client) -> Vec<Event> {
    let now = chrono::Local::now();
    let today = now.format("%Y-%m-%d").to_string();
    let cur_year = now.year();
    let cur_month = now.month();

    let (jamboree, p62, razz, apolo, helio, curt) = tokio::join!(
        fetch_jamboree(client, &today),
        fetch_parallel62(client, &today),
        fetch_razzmatazz(client, &today),
        fetch_apolo(client, &today, cur_year, cur_month),
        fetch_heliogabal(client, &today),
        fetch_curtcircuit(client, &today, cur_year, cur_month),
    );

    let mut all = Vec::new();
    all.extend(jamboree);
    all.extend(p62);
    all.extend(razz);
    all.extend(apolo);
    all.extend(helio);
    all.extend(curt);
    all
}

// ============================================================================
// 1. JAMBOREE (The Events Calendar REST API v1)
// ============================================================================

#[derive(Debug, Deserialize)]
struct TribeResponse {
    #[serde(default)]
    events: Vec<TribeEvent>,
    #[serde(default)]
    total_pages: usize,
}

#[derive(Debug, Deserialize)]
struct TribeEvent {
    id: Option<serde_json::Value>,
    title: Option<String>,
    url: Option<String>,
    start_date: Option<String>,
    end_date: Option<String>,
    cost: Option<String>,
    venue: Option<serde_json::Value>,
}

async fn fetch_jamboree(client: &Client, today: &str) -> Vec<Event> {
    let mut out = Vec::new();
    for page in 1..=2 {
        let page_str = page.to_string();
        let resp = match client
            .get("https://jamboreejazz.com/wp-json/tribe/events/v1/events")
            .query(&[("per_page", "50"), ("page", page_str.as_str())])
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => break,
        };

        let parsed: TribeResponse = match resp.json().await {
            Ok(p) => p,
            Err(_) => break,
        };

        let total_pages = parsed.total_pages;
        for ev in parsed.events {
            let Some(raw_title) = ev.title else { continue };
            let title = clean_text(&raw_title);
            if title.is_empty() {
                continue;
            }
            let Some(start_raw) = ev.start_date else { continue };
            let start_date: String = start_raw.chars().take(10).collect();
            if start_date.as_str() < today {
                continue;
            }
            let end_date = ev
                .end_date
                .map(|d| d.chars().take(10).collect::<String>())
                .filter(|d| d.len() == 10 && d >= &start_date);

            let venue_name = ev
                .venue
                .as_ref()
                .and_then(|v| v.get("venue"))
                .and_then(|v| v.as_str())
                .map(clean_text)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Jamboree Jazz Club".to_string());

            let is_free = ev
                .cost
                .as_deref()
                .map(text_indicates_free)
                .unwrap_or(false);

            let id_part = ev
                .id
                .and_then(|v| {
                    v.as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| v.as_str().map(str::to_string))
                })
                .unwrap_or_else(|| format!("{}_{}", title, start_date));

            out.push(Event {
                id: format!("sala_jamboree_{}", id_part),
                title,
                start_date,
                end_date,
                municipality: "Barcelona".to_string(),
                venue: Some(venue_name),
                category: Some("Música i concerts".to_string()),
                is_free,
                url: ev.url,
                source: "salas_bcn".to_string(),
            });
        }

        if page >= total_pages {
            break;
        }
    }
    out
}

// ============================================================================
// 2. PARAL·LEL 62 (WordPress REST API /wp-json/wp/v2/event)
// ============================================================================

#[derive(Debug, Deserialize)]
struct P62Event {
    id: Option<u64>,
    link: Option<String>,
    title: Option<WpRendered>,
    #[serde(default)]
    class_list: Vec<String>,
    yoast_head_json: Option<P62Yoast>,
}

#[derive(Debug, Deserialize)]
struct WpRendered {
    rendered: Option<String>,
}

#[derive(Debug, Deserialize)]
struct P62Yoast {
    description: Option<String>,
}

async fn fetch_parallel62(client: &Client, today: &str) -> Vec<Event> {
    let resp = match client
        .get("https://paral-lel62.cat/wp-json/wp/v2/event")
        .query(&[("per_page", "80")])
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        _ => return Vec::new(),
    };

    let items: Vec<P62Event> = match resp.json().await {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };

    let mut out = Vec::new();
    for item in items {
        let Some(link) = item.link else { continue };
        // Nos quedamos solo con las fichas en catalán (/programacio/ sin /es/ ni /en/) para no triplicar idiomas
        if link.contains("/es/programacio/") || link.contains("/en/programacio/") {
            continue;
        }
        let Some(raw_title) = item.title.and_then(|t| t.rendered) else {
            continue;
        };
        let title = clean_text(&raw_title);
        if title.is_empty() {
            continue;
        }

        let desc = item
            .yoast_head_json
            .and_then(|y| y.description)
            .unwrap_or_default();

        let Some(start_date) = parse_catalan_text_date_with_year(&desc) else {
            continue;
        };
        if start_date.as_str() < today {
            continue;
        }

        let classes_joined = item.class_list.join(" ");
        let category = if classes_joined.contains("concert") || classes_joined.contains("musica") {
            "Música i concerts".to_string()
        } else {
            normalize_category(Some(&classes_joined), &title)
        };

        let is_club = classes_joined.contains("club-62");
        let venue = if is_club {
            "Paral·lel 62 · Club 62".to_string()
        } else {
            "Sala Paral·lel 62".to_string()
        };

        let id = format!(
            "sala_p62_{}",
            item.id
                .map(|n| n.to_string())
                .unwrap_or_else(|| format!("{}_{}", title, start_date))
        );

        out.push(Event {
            id,
            title,
            start_date,
            end_date: None,
            municipality: "Barcelona".to_string(),
            venue: Some(venue),
            category: Some(category),
            is_free: text_indicates_free(&desc),
            url: Some(link),
            source: "salas_bcn".to_string(),
        });
    }
    out
}

// ============================================================================
// 3. SALA RAZZMATAZZ (/ca/agenda/concerts/)
// ============================================================================

async fn fetch_razzmatazz(client: &Client, today: &str) -> Vec<Event> {
    let resp = match client
        .get("https://www.salarazzmatazz.com/ca/agenda/concerts/")
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        _ => return Vec::new(),
    };

    let Ok(html) = resp.text().await else {
        return Vec::new();
    };

    parse_razzmatazz_html(&html, today)
}

fn parse_razzmatazz_html(html: &str, today: &str) -> Vec<Event> {
    let mut out = Vec::new();

    for part in html.split("<article class=\"bg-black/").skip(1) {
        let card = part.split("</article>").next().unwrap_or(part);

        let Some(href) = extract_attr_starting_with(card, "href=\"", "/ca/agenda/") else {
            continue;
        };
        let slug_seg = href
            .trim_start_matches("/ca/agenda/")
            .trim_matches('/');
        let Some(start_date) = parse_razz_slug_date(slug_seg) else {
            continue;
        };
        if start_date.as_str() < today {
            continue;
        }

        let Some(h3_raw) = extract_tag_inner(card, "<h3", "</h3>") else {
            continue;
        };
        let title = clean_html_comments_and_text(h3_raw);
        if title.is_empty() {
            continue;
        }

        // Detecta Sala 1, Sala 2 o Sala 3 en las etiquetas de la tarjeta
        let mut room = None;
        for sp in card.split("<span").skip(1) {
            if let Some(gt) = sp.find('>') {
                if let Some(end_sp) = sp[gt + 1..].find("</span>") {
                    let badge = clean_html_comments_and_text(&sp[gt + 1..gt + 1 + end_sp]);
                    if badge.starts_with("Sala ") && badge.len() <= 10 {
                        room = Some(badge);
                        break;
                    }
                }
            }
        }

        let venue = match room {
            Some(r) => format!("Sala Razzmatazz ({})", r),
            None => "Sala Razzmatazz".to_string(),
        };

        let url = format!("https://www.salarazzmatazz.com{}", href);

        out.push(Event {
            id: format!("sala_razz_{}", slug_seg),
            title,
            start_date,
            end_date: None,
            municipality: "Barcelona".to_string(),
            venue: Some(venue),
            category: Some("Música i concerts".to_string()),
            is_free: text_indicates_free(card),
            url: Some(url),
            source: "salas_bcn".to_string(),
        });
    }

    out
}

fn parse_razz_slug_date(slug: &str) -> Option<String> {
    let parts: Vec<&str> = slug.split('-').collect();
    if parts.len() < 3 {
        return None;
    }
    // Formato DD-MM-YYYY-artista o YYYY-MM-DD-artista
    if parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts[0].chars().all(|c| c.is_ascii_digit())
        && parts[1].chars().all(|c| c.is_ascii_digit())
        && parts[2].chars().all(|c| c.is_ascii_digit())
    {
        return Some(format!("{}-{}-{}", parts[0], parts[1], parts[2]));
    }
    if parts[0].len() == 2
        && parts[1].len() == 2
        && parts[2].len() == 4
        && parts[0].chars().all(|c| c.is_ascii_digit())
        && parts[1].chars().all(|c| c.is_ascii_digit())
        && parts[2].chars().all(|c| c.is_ascii_digit())
    {
        return Some(format!("{}-{}-{}", parts[2], parts[1], parts[0]));
    }
    None
}

// ============================================================================
// 4. SALA APOLO & LA (2) D'APOLO (/cat/agenda?page=0..5)
// ============================================================================

async fn fetch_apolo(client: &Client, today: &str, cur_year: i32, cur_month: u32) -> Vec<Event> {
    let mut out = Vec::new();
    for page in 0..=4 {
        let url = if page == 0 {
            "https://www.sala-apolo.com/cat/agenda".to_string()
        } else {
            format!("https://www.sala-apolo.com/cat/agenda?page={}", page)
        };

        let resp = match client.get(&url).send().await {
            Ok(r) if r.status().is_success() => r,
            _ => break,
        };
        let Ok(html) = resp.text().await else { break };
        let page_events = parse_apolo_html(&html, today, cur_year, cur_month);
        let has_more = html.contains("c-agenda__more");
        out.extend(page_events);
        if !has_more {
            break;
        }
    }
    out
}

fn parse_apolo_html(html: &str, today: &str, cur_year: i32, cur_month: u32) -> Vec<Event> {
    let mut out = Vec::new();
    let mut current_header_date: Option<String> = None;

    // Recorremos bloques por separador de fecha o de evento manteniendo el último encabezado de día
    let mut cursor = 0;
    while cursor < html.len() {
        let next_date = html[cursor..].find("c-results__date--big");
        let next_event = html[cursor..].find("c-results__event__body");

        match (next_date, next_event) {
            (Some(d_off), Some(e_off)) if d_off < e_off => {
                let start = cursor + d_off;
                if let Some(end_h3) = html[start..].find("</h3>") {
                    let block = &html[start..start + end_h3];
                    current_header_date = parse_apolo_date_header(block, cur_year, cur_month);
                    cursor = start + end_h3 + 5;
                } else {
                    break;
                }
            }
            (_, Some(e_off)) => {
                let start = cursor + e_off;
                let rest = &html[start..];
                let end_bound = rest
                    .find("c-results__event__separator")
                    .or_else(|| rest[22..].find("c-results__event__body").map(|i| i + 22))
                    .unwrap_or(rest.len().min(3000));
                let card = &rest[..end_bound];

                if let Some(ev) = parse_apolo_card(card, current_header_date.as_deref(), today) {
                    out.push(ev);
                }
                cursor = start + 22;
            }
            _ => break,
        }
    }

    out
}

fn parse_apolo_date_header(block: &str, cur_year: i32, cur_month: u32) -> Option<String> {
    let text = clean_text(block);
    let mut day: Option<u32> = None;
    let mut month: Option<u32> = None;
    for tok in text.split_whitespace() {
        if day.is_none() {
            if let Ok(d) = tok.parse::<u32>() {
                if (1..=31).contains(&d) {
                    day = Some(d);
                    continue;
                }
            }
        }
        if month.is_none() {
            month = month_from_catalan_name(tok);
        }
    }
    let (d, m) = (day?, month?);
    let year = infer_upcoming_year(m, cur_year, cur_month);
    Some(format!("{:04}-{:02}-{:02}", year, m, d))
}

fn parse_apolo_card(card: &str, fallback_date: Option<&str>, today: &str) -> Option<Event> {
    let meta_raw = extract_tag_inner(card, "<span class=\"c-leadMeta\"", "</span>")?;
    let meta = clean_text(meta_raw);
    let meta_folded = fold_ascii(&meta);

    // Filtramos sesiones nocturnas de discoteca/club para quedarnos con conciertos y espectáculos
    let is_concert_or_live = meta_folded.contains("concert")
        || meta_folded.contains("cicle")
        || meta_folded.contains("festival")
        || meta_folded.contains("espectacle")
        || meta_folded.contains("live");
    if !is_concert_or_live {
        return None;
    }

    let href = extract_attr_starting_with(card, "href=\"", "/cat/event/")?;

    // Fecha desde el propio slug (-YYYYMMDD-) o desde el encabezado de día
    let start_date = extract_yyyymmdd_from_apolo_href(href)
        .or_else(|| fallback_date.map(str::to_string))?;
    if start_date.as_str() < today {
        return None;
    }

    // Extraemos el <a ... class="c-results__event__title">...</a> eliminando <span class="c-titleState">
    let title_pos = card.find("c-results__event__title")?;
    let after_class = &card[title_pos..];
    let gt = after_class.find('>')?;
    let end_a = after_class[gt + 1..].find("</a>")?;
    let raw_a_inner = &after_class[gt + 1..gt + 1 + end_a];

    let without_state = if let Some(st_idx) = raw_a_inner.find("<span class=\"c-titleState\"") {
        &raw_a_inner[..st_idx]
    } else {
        raw_a_inner
    };
    let title = clean_text(without_state);
    if title.is_empty() {
        return None;
    }

    let venue = if meta.contains("La (2)") {
        "La (2) d'Apolo".to_string()
    } else if meta.contains("La (3)") {
        "La (3) d'Apolo".to_string()
    } else if meta.contains("La Cinc") {
        "Sala Apolo · La Cinc".to_string()
    } else {
        "Sala Apolo".to_string()
    };

    let is_free = text_indicates_free(card);
    let slug = href.trim_start_matches("/cat/event/").trim_matches('/');

    Some(Event {
        id: format!("sala_apolo_{}", slug),
        title,
        start_date,
        end_date: None,
        municipality: "Barcelona".to_string(),
        venue: Some(venue),
        category: Some("Música i concerts".to_string()),
        is_free,
        url: Some(format!("https://www.sala-apolo.com{}", href)),
        source: "salas_bcn".to_string(),
    })
}

fn extract_yyyymmdd_from_apolo_href(href: &str) -> Option<String> {
    for seg in href.split('-') {
        if seg.len() == 8 && seg.starts_with("202") && seg.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!("{}-{}-{}", &seg[0..4], &seg[4..6], &seg[6..8]));
        }
    }
    None
}

// ============================================================================
// 5. HELIOGÀBAL (https://www.heliogabal.com/)
// ============================================================================

async fn fetch_heliogabal(client: &Client, today: &str) -> Vec<Event> {
    let resp = match client.get("https://www.heliogabal.com/").send().await {
        Ok(r) if r.status().is_success() => r,
        _ => return Vec::new(),
    };
    let Ok(html) = resp.text().await else {
        return Vec::new();
    };

    parse_heliogabal_html(&html, today)
}

fn parse_heliogabal_html(html: &str, today: &str) -> Vec<Event> {
    let mut out = Vec::new();

    for chunk in html.split("<div class=\"data\">").skip(1) {
        let Some(end_data) = chunk.find("</div>") else {
            continue;
        };
        let date_raw = clean_text(&chunk[..end_data]);
        let Some(start_date) = parse_catalan_text_date_with_year(&date_raw) else {
            continue;
        };
        if start_date.as_str() < today {
            continue;
        }

        let card_body = &chunk[end_data..chunk.len().min(end_data + 2500)];
        let Some(raw_title) = extract_tag_inner(card_body, "<h2 class=\"event-title\"", "</h2>")
        else {
            continue;
        };
        let title = clean_text(&raw_title.replace("<br>", " ").replace("<br/>", " "));
        if title.is_empty() {
            continue;
        }

        let before_h2 = card_body.split("<h2").next().unwrap_or("");
        let url = extract_attr_starting_with(before_h2, "href=\"", "http")
            .map(str::to_string)
            .or_else(|| Some("https://www.heliogabal.com/".to_string()));

        let is_free = text_indicates_free(before_h2);

        out.push(Event {
            id: format!("sala_helio_{}_{}", start_date, fold_ascii(&title)),
            title,
            start_date,
            end_date: None,
            municipality: "Barcelona".to_string(),
            venue: Some("Heliogàbal (Gràcia)".to_string()),
            category: Some("Música i concerts".to_string()),
            is_free,
            url,
            source: "salas_bcn".to_string(),
        });
    }

    out
}

// ============================================================================
// 6. CURTCIRCUIT — ASACC (https://www.curtcircuit.com/)
// ============================================================================

async fn fetch_curtcircuit(
    client: &Client,
    today: &str,
    cur_year: i32,
    cur_month: u32,
) -> Vec<Event> {
    let resp = match client.get("https://www.curtcircuit.com/").send().await {
        Ok(r) if r.status().is_success() => r,
        _ => return Vec::new(),
    };
    let Ok(html) = resp.text().await else {
        return Vec::new();
    };

    parse_curtcircuit_html(&html, today, cur_year, cur_month)
}

fn parse_curtcircuit_html(html: &str, today: &str, cur_year: i32, cur_month: u32) -> Vec<Event> {
    let mut out = Vec::new();

    for part in html.split("sp-type-header").skip(1) {
        let Some(gt) = part.find('>') else { continue };
        let Some(end_h1) = part[gt + 1..].find("</h1>") else {
            continue;
        };
        let title = clean_text(&part[gt + 1..gt + 1 + end_h1]);
        if title.is_empty() {
            continue;
        }

        let after_h1 = &part[gt + 1 + end_h1..part.len().min(gt + 1 + end_h1 + 2000)];
        let Some(p_inner) = extract_tag_inner(after_h1, "<p", "</p>") else {
            continue;
        };

        // Formato esperado: "Ds. 20 de febrer, 21:00H<br>La Nau (Barcelona)"
        let lines: Vec<String> = p_inner
            .split("<br")
            .map(|seg| {
                let s = if let Some(idx) = seg.find('>') {
                    &seg[idx + 1..]
                } else {
                    seg
                };
                clean_text(s)
            })
            .filter(|s| !s.is_empty())
            .collect();

        if lines.len() < 2 {
            continue;
        }

        let Some(start_date) = parse_catalan_day_month(&lines[0], cur_year, cur_month) else {
            continue;
        };
        if start_date.as_str() < today {
            continue;
        }

        // Extraemos "Sala (Municipio)" y filtramos exclusivamente municipios del Barcelonès
        let venue_line = &lines[1];
        let (venue_name, raw_city) = if let (Some(lp), Some(rp)) =
            (venue_line.rfind('('), venue_line.rfind(')'))
        {
            if lp < rp {
                (
                    venue_line[..lp].trim().to_string(),
                    venue_line[lp + 1..rp].trim().to_string(),
                )
            } else {
                continue;
            }
        } else {
            continue;
        };

        let Some(municipality) = normalize_barcelones_municipality(&raw_city) else {
            continue;
        };

        let url = extract_attr_starting_with(after_h1, "href=\"", "http")
            .map(str::to_string)
            .or_else(|| Some("https://www.curtcircuit.com/".to_string()));

        out.push(Event {
            id: format!(
                "sala_curt_{}_{}_{}",
                start_date,
                fold_ascii(&venue_name),
                fold_ascii(&title)
            ),
            title,
            start_date,
            end_date: None,
            municipality,
            venue: if venue_name.is_empty() {
                None
            } else {
                Some(venue_name)
            },
            category: Some("Música i concerts".to_string()),
            is_free: false,
            url,
            source: "salas_bcn".to_string(),
        });
    }

    out
}

// ============================================================================
// Helpers de extracción HTML y fechas en catalán
// ============================================================================

fn extract_tag_inner<'a>(haystack: &'a str, open_prefix: &str, close_tag: &str) -> Option<&'a str> {
    let start = haystack.find(open_prefix)?;
    let after = &haystack[start + open_prefix.len()..];
    let gt = after.find('>')?;
    let content = &after[gt + 1..];
    let end = content.find(close_tag)?;
    Some(&content[..end])
}

fn extract_attr_starting_with<'a>(
    haystack: &'a str,
    attr_open: &str,
    val_prefix: &str,
) -> Option<&'a str> {
    let mut search_from = 0;
    while let Some(pos) = haystack[search_from..].find(attr_open) {
        let val_start = search_from + pos + attr_open.len();
        let rest = &haystack[val_start..];
        if let Some(end_q) = rest.find('"') {
            let candidate = &rest[..end_q];
            if candidate.starts_with(val_prefix) {
                return Some(candidate);
            }
            search_from = val_start + end_q + 1;
        } else {
            break;
        }
    }
    None
}

fn clean_html_comments_and_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 4..].find("-->") {
            rest = &rest[start + 4 + end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    clean_text(&out)
}

fn month_from_catalan_name(token: &str) -> Option<u32> {
    let f = fold_ascii(token);
    let clean: String = f.chars().filter(|c| c.is_ascii_alphabetic()).collect();
    match clean.as_str() {
        "gener" | "gen" | "enero" | "jan" => Some(1),
        "febrer" | "febr" | "feb" | "febrero" => Some(2),
        "marc" | "mar" | "marzo" => Some(3),
        "abril" | "abr" | "apr" => Some(4),
        "maig" | "mayo" | "may" => Some(5),
        "juny" | "jun" | "junio" => Some(6),
        "juliol" | "jul" | "julio" => Some(7),
        "agost" | "ag" | "ago" | "agosto" | "aug" => Some(8),
        "setembre" | "set" | "sept" | "septiembre" | "sep" => Some(9),
        "octubre" | "oct" => Some(10),
        "novembre" | "nov" | "noviembre" => Some(11),
        "desembre" | "des" | "dic" | "diciembre" | "dec" => Some(12),
        _ => None,
    }
}

fn infer_upcoming_year(month: u32, cur_year: i32, cur_month: u32) -> i32 {
    if month + 2 < cur_month {
        cur_year + 1
    } else {
        cur_year
    }
}

/// Parsea fechas con año explícito en texto catalán/castellano, p. ej.:
/// "DIJOUS 14 GENER 2027" o "...actuarà el dia 21 març 2027 - Diumenge..."
fn parse_catalan_text_date_with_year(text: &str) -> Option<String> {
    let cleaned: String = fold_ascii(text)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();

    for i in 0..tokens.len() {
        let Ok(day) = tokens[i].parse::<u32>() else {
            continue;
        };
        if !(1..=31).contains(&day) {
            continue;
        }

        // Busca mes en i+1 o i+2 (por si hay preposición "de" / "d")
        for m_idx in [i + 1, i + 2] {
            if m_idx >= tokens.len() {
                continue;
            }
            let Some(month) = month_from_catalan_name(tokens[m_idx]) else {
                continue;
            };
            // Busca año de 4 dígitos en m_idx+1 o m_idx+2
            for y_idx in [m_idx + 1, m_idx + 2] {
                if y_idx >= tokens.len() {
                    continue;
                }
                if let Ok(year) = tokens[y_idx].parse::<i32>() {
                    if (2024..=2035).contains(&year) {
                        return Some(format!("{:04}-{:02}-{:02}", year, month, day));
                    }
                }
            }
        }
    }
    None
}

/// Parsea fechas sin año como "Ds. 20 de febrer, 21:00H" infiriendo el año próximo.
fn parse_catalan_day_month(text: &str, cur_year: i32, cur_month: u32) -> Option<String> {
    let cleaned: String = fold_ascii(text)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    let tokens: Vec<&str> = cleaned.split_whitespace().collect();

    for i in 0..tokens.len() {
        let Ok(day) = tokens[i].parse::<u32>() else {
            continue;
        };
        if !(1..=31).contains(&day) {
            continue;
        }
        for m_idx in [i + 1, i + 2] {
            if m_idx < tokens.len() {
                if let Some(month) = month_from_catalan_name(tokens[m_idx]) {
                    let year = infer_upcoming_year(month, cur_year, cur_month);
                    return Some(format!("{:04}-{:02}-{:02}", year, month, day));
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_razzmatazz_dates_and_cards() {
        assert_eq!(
            parse_razz_slug_date("17-12-2026-ruslana"),
            Some("2026-12-17".to_string())
        );
        assert_eq!(
            parse_razz_slug_date("2026-12-19-jp-fernandez"),
            Some("2026-12-19".to_string())
        );

        let sample = r#"
        <article class="bg-black/10 grid" data-v-f2f71de5>
          <a href="/ca/agenda/18-12-2026-defecto-2000/"></a>
          <span><!--[-->Concerts<!--]--></span>
          <span><!--[-->Sala 3<!--]--></span>
          <h3 class="text-lg">Defecto 2000: Meteosat + L-Kan</h3>
        </article>"#;
        let evs = parse_razzmatazz_html(sample, "2026-12-17");
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].title, "Defecto 2000: Meteosat + L-Kan");
        assert_eq!(evs[0].start_date, "2026-12-18");
        assert_eq!(evs[0].venue.as_deref(), Some("Sala Razzmatazz (Sala 3)"));
    }

    #[test]
    fn parses_catalan_dates_and_curtcircuit() {
        assert_eq!(
            parse_catalan_text_date_with_year("Maria del Mar Bonet actuarà el dia 21 març 2027 - Diumenge"),
            Some("2027-03-21".to_string())
        );
        assert_eq!(
            parse_catalan_text_date_with_year("DISSABTE 2 GENER 2027"),
            Some("2027-01-02".to_string())
        );

        let curt_html = r#"
        <h1 class="sp-type-header">Pinpilinpussies + PATIMENT</h1>
        <div><p>Ds. 20 de febrer, 21:00H<br>La Nau (Barcelona)</p></div>
        <div><a href="https://www.codetickets.com/portal/curtcircuit/online/38290/test">Entrades</a></div>
        <h1 class="sp-type-header">Concert Fora Comarca</h1>
        <div><p>Ds. 20 de febrer, 21:00H<br>La Boîte (Lleida)</p></div>
        "#;
        let evs = parse_curtcircuit_html(curt_html, "2026-12-17", 2026, 12);
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].title, "Pinpilinpussies + PATIMENT");
        assert_eq!(evs[0].start_date, "2027-02-20");
        assert_eq!(evs[0].venue.as_deref(), Some("La Nau"));
        assert_eq!(evs[0].municipality, "Barcelona");
    }
}
