use crate::models::Event;
use crate::normalize::fold_ascii;
use std::collections::{HashMap, HashSet};

const STOPWORDS: &[&str] = &[
    "de", "del", "dels", "la", "les", "el", "els", "un", "una", "uns", "unes", "al", "als", "a",
    "en", "amb", "per", "i", "o", "que", "es", "se", "su", "con", "por", "para", "the", "of", "d",
    "l", "s", "n",
];

const GENERIC_PREFIXES: &[&str] = &[
    "exposicio temporal",
    "exposicio permanent",
    "exposicio col lectiva",
    "exposicio",
    "hora del conte",
    "concert de",
    "concert",
    "taller de",
    "taller",
    "espectacle",
    "xerrada",
    "conferencia",
    "visita guiada",
    "cicle",
    "projeccio",
];

struct EventFingerprint {
    city_key: String,
    full_title_key: String,
    core_title_key: String,
    tokens: HashSet<String>,
    venue_tokens: HashSet<String>,
    deep_url_key: Option<String>,
}

/// Deduplica eventos procedentes de múltiples fuentes y fusiona metadatos complementarios
/// (espacio, categoría específica, URL, fecha fin y gratuidad).
pub fn deduplicate_events(events: Vec<Event>) -> Vec<Event> {
    let mut kept: Vec<Event> = Vec::with_capacity(events.len());
    let mut fps: Vec<EventFingerprint> = Vec::with_capacity(events.len());
    let mut seen_ids: HashSet<String> = HashSet::with_capacity(events.len());

    // Índice rápido por municipio para comparar solo candidatos de la misma localidad
    let mut by_city: HashMap<String, Vec<usize>> = HashMap::new();

    for ev in events {
        if !seen_ids.insert(ev.id.clone()) {
            continue;
        }

        let fp = build_fingerprint(&ev);
        let mut matched_idx: Option<usize> = None;

        if let Some(candidates) = by_city.get(&fp.city_key) {
            for &idx in candidates {
                if is_duplicate(&kept[idx], &fps[idx], &ev, &fp) {
                    matched_idx = Some(idx);
                    break;
                }
            }
        }

        if let Some(idx) = matched_idx {
            merge_event(&mut kept[idx], &ev);
            fps[idx] = build_fingerprint(&kept[idx]);
        } else {
            let new_idx = kept.len();
            by_city
                .entry(fp.city_key.clone())
                .or_default()
                .push(new_idx);
            kept.push(ev);
            fps.push(fp);
        }
    }

    kept
}

fn is_duplicate(
    a: &Event,
    fp_a: &EventFingerprint,
    b: &Event,
    fp_b: &EventFingerprint,
) -> bool {
    let same_start = a.start_date == b.start_date;
    let dates_overlap = ranges_overlap(
        &a.start_date,
        a.end_date.as_deref(),
        &b.start_date,
        b.end_date.as_deref(),
    );

    if !same_start && !dates_overlap {
        return false;
    }

    // Si el título es muy corto/genérico (p. ej. "Concert de Nadal") y ambos tienen espacios
    // distintos sin palabras en común, son dos actos distintos en la misma ciudad.
    let short_or_generic = fp_a.tokens.len() <= 2 || fp_b.tokens.len() <= 2 || fp_a.full_title_key.len() <= 18;
    let conflicting_venues = !fp_a.venue_tokens.is_empty()
        && !fp_b.venue_tokens.is_empty()
        && fp_a.venue_tokens.is_disjoint(&fp_b.venue_tokens);

    // 1. Misma URL profunda (no portada genérica) y fechas solapadas con al menos 1 token común
    if let (Some(ua), Some(ub)) = (&fp_a.deep_url_key, &fp_b.deep_url_key) {
        if ua == ub && (same_start || !fp_a.tokens.is_disjoint(&fp_b.tokens)) {
            return true;
        }
    }

    // 2. Título normalizado idéntico
    if !fp_a.full_title_key.is_empty() && fp_a.full_title_key == fp_b.full_title_key {
        if short_or_generic && conflicting_venues {
            return false;
        }
        if same_start {
            return true;
        }
        // Exposiciones o ciclos con fechas solapadas y título largo o mismo espacio
        if dates_overlap && (fp_a.full_title_key.len() >= 20 || !conflicting_venues) {
            return true;
        }
    }

    // 3. Núcleo del título idéntico (sin prefijos como "Concert:", "Taller", "Exposició") el mismo día
    if same_start
        && fp_a.core_title_key.len() >= 12
        && fp_a.core_title_key == fp_b.core_title_key
        && !(short_or_generic && conflicting_venues)
    {
        return true;
    }

    // 4. Alta similitud de tokens significativos el mismo día
    if same_start && fp_a.tokens.len() >= 3 && fp_b.tokens.len() >= 3 {
        let inter = fp_a.tokens.intersection(&fp_b.tokens).count();
        let union = fp_a.tokens.union(&fp_b.tokens).count();
        let min_len = fp_a.tokens.len().min(fp_b.tokens.len());

        let jaccard = inter as f32 / union as f32;
        let containment = inter as f32 / min_len as f32;

        let same_venue = !fp_a.venue_tokens.is_empty()
            && !fp_b.venue_tokens.is_empty()
            && !fp_a.venue_tokens.is_disjoint(&fp_b.venue_tokens);

        if jaccard >= 0.80 {
            return true;
        }
        if same_venue && (jaccard >= 0.62 || (min_len >= 3 && containment >= 0.85)) {
            return true;
        }
    }

    false
}

fn merge_event(target: &mut Event, incoming: &Event) {
    // Fecha de fin
    match (&target.end_date, &incoming.end_date) {
        (None, Some(end)) => target.end_date = Some(end.clone()),
        (Some(cur), Some(inc)) if inc > cur && cur == &target.start_date => {
            target.end_date = Some(inc.clone());
        }
        _ => {}
    }

    // Espacio: rellenar si falta o si el entrante es más descriptivo que solo el distrito
    match (&target.venue, &incoming.venue) {
        (None, Some(v)) => target.venue = Some(v.clone()),
        (Some(cur), Some(inc)) if cur.len() < 8 && inc.len() > cur.len() => {
            target.venue = Some(inc.clone());
        }
        _ => {}
    }

    // Categoría: mejorar "Altres activitats" si la otra fuente tiene una categoría concreta
    let target_is_generic = target
        .category
        .as_deref()
        .map(|c| c.is_empty() || c == "Altres activitats")
        .unwrap_or(true);
    let incoming_is_specific = incoming
        .category
        .as_deref()
        .map(|c| !c.is_empty() && c != "Altres activitats")
        .unwrap_or(false);
    if target_is_generic && incoming_is_specific {
        target.category = incoming.category.clone();
    }

    // URL: completar si falta
    if target.url.is_none() && incoming.url.is_some() {
        target.url = incoming.url.clone();
    }

    // Gratuidad
    if incoming.is_free {
        target.is_free = true;
    }
}

fn build_fingerprint(ev: &Event) -> EventFingerprint {
    let city_key = normalize_alnum(&ev.municipality);
    let folded_title = fold_ascii(&ev.title);
    let alnum_words = tokenize_all(&folded_title);
    let full_title_key = alnum_words.join(" ");

    let mut core = full_title_key.as_str();
    for prefix in GENERIC_PREFIXES {
        if let Some(rest) = core.strip_prefix(prefix) {
            let trimmed = rest.trim();
            if trimmed.len() >= 6 {
                core = trimmed;
                break;
            }
        }
    }
    let core_title_key = strip_leading_stopwords(core);

    let tokens: HashSet<String> = alnum_words
        .into_iter()
        .filter(|w| w.len() >= 3 && !STOPWORDS.contains(&w.as_str()))
        .collect();

    let venue_tokens: HashSet<String> = ev
        .venue
        .as_deref()
        .map(|v| {
            tokenize_all(&fold_ascii(v))
                .into_iter()
                .filter(|w| {
                    w.len() >= 3
                        && !STOPWORDS.contains(&w.as_str())
                        && !matches!(
                            w.as_str(),
                            "carrer" | "placa" | "avinguda" | "passeig" | "barcelona" | "badalona"
                        )
                })
                .collect()
        })
        .unwrap_or_default();

    let deep_url_key = ev.url.as_deref().and_then(canonical_deep_url);

    EventFingerprint {
        city_key,
        full_title_key,
        core_title_key,
        tokens,
        venue_tokens,
        deep_url_key,
    }
}

fn tokenize_all(folded: &str) -> Vec<String> {
    folded
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

fn normalize_alnum(raw: &str) -> String {
    tokenize_all(&fold_ascii(raw)).join(" ")
}

fn strip_leading_stopwords(s: &str) -> String {
    let words: Vec<&str> = s.split_whitespace().collect();
    let mut start = 0;
    while start < words.len() && STOPWORDS.contains(&words[start]) {
        start += 1;
    }
    words[start..].join(" ")
}

fn canonical_deep_url(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_ascii_lowercase();
    if let Some(rest) = s.strip_prefix("https://") {
        s = rest.to_string();
    } else if let Some(rest) = s.strip_prefix("http://") {
        s = rest.to_string();
    }
    if let Some(rest) = s.strip_prefix("www.") {
        s = rest.to_string();
    }
    if let Some(q_idx) = s.find('?') {
        // Conservamos query solo si contiene un id de ficha (ej. escenari.diba.cat/fitxa?id=...)
        let query = &s[q_idx + 1..];
        if !query.contains("id=") {
            s.truncate(q_idx);
        }
    }
    if let Some(h_idx) = s.find('#') {
        s.truncate(h_idx);
    }
    let s = s.trim_end_matches('/').to_string();
    // Exigimos al menos 2 segmentos de ruta profundos para no colisionar en URLs de portada/festival
    let segments: Vec<&str> = s.split('/').filter(|seg| !seg.is_empty()).collect();
    if segments.len() >= 3 && segments.last().map(|l| l.len() >= 8).unwrap_or(false) {
        Some(s)
    } else {
        None
    }
}

fn ranges_overlap(s1: &str, e1: Option<&str>, s2: &str, e2: Option<&str>) -> bool {
    let end1 = e1.unwrap_or(s1);
    let end2 = e2.unwrap_or(s2);
    s1 <= end2 && s2 <= end1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_event(
        id: &str,
        title: &str,
        start: &str,
        city: &str,
        venue: Option<&str>,
        url: Option<&str>,
        source: &str,
    ) -> Event {
        Event {
            id: id.to_string(),
            title: title.to_string(),
            start_date: start.to_string(),
            end_date: None,
            municipality: city.to_string(),
            venue: venue.map(str::to_string),
            category: Some("Altres activitats".to_string()),
            is_free: false,
            url: url.map(str::to_string),
            source: source.to_string(),
        }
    }

    #[test]
    fn merges_same_event_across_sources_and_enriches_fields() {
        let mut e1 = mk_event(
            "gencat_1",
            "Exposició col·lectiva 'EOT. Un viatge a nous entorns'",
            "2026-12-17",
            "Barcelona",
            None,
            None,
            "gencat",
        );
        e1.category = Some("Altres activitats".to_string());

        let mut e2 = mk_event(
            "esdev_2",
            "Exposicio collectiva \"EOT. Un viatge a nous entorns\"",
            "2026-12-17",
            "Barcelona",
            Some("Galeria La Galleria"),
            Some("https://www.barcelona.cat/biennalartsdigitals/ca/mes-biennal/eot-un-viatge"),
            "esdeveniments",
        );
        e2.category = Some("Exposicions i museus".to_string());
        e2.is_free = true;

        let out = deduplicate_events(vec![e1, e2]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].venue.as_deref(), Some("Galeria La Galleria"));
        assert_eq!(out[0].category.as_deref(), Some("Exposicions i museus"));
        assert!(out[0].is_free);
        assert!(out[0].url.is_some());
    }

    #[test]
    fn merges_prefix_variants_on_same_day() {
        let e1 = mk_event(
            "diba_1",
            "HORA DEL CONTE. 'La rínxols d'or i els tres ossos'",
            "2026-12-18",
            "Santa Coloma de Gramenet",
            Some("Biblioteca Can Peixauet"),
            None,
            "diba",
        );
        let e2 = mk_event(
            "esdev_1",
            "La rínxols d’or i els tres ossos",
            "2026-12-18",
            "Santa Coloma de Gramenet",
            Some("Biblioteca Can Peixauet"),
            None,
            "esdeveniments",
        );

        let out = deduplicate_events(vec![e1, e2]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn keeps_distinct_generic_events_at_different_venues() {
        let e1 = mk_event(
            "a1",
            "Concert de Nadal",
            "2026-12-20",
            "Barcelona",
            Some("L'Auditori"),
            Some("https://www.barcelona.cat/sonsdeciutat/ca"),
            "gencat",
        );
        let e2 = mk_event(
            "b2",
            "Concert de Nadal",
            "2026-12-20",
            "Barcelona",
            Some("Palau de la Música Catalana"),
            Some("https://www.barcelona.cat/sonsdeciutat/ca"),
            "esdeveniments",
        );

        let out = deduplicate_events(vec![e1, e2]);
        assert_eq!(out.len(), 2);
    }
}
