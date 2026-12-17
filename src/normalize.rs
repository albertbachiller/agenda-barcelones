/// Limpia entidades HTML habituales, BOM y espacios sobrantes.
pub fn clean_text(raw: &str) -> String {
    let stripped = raw
        .trim_matches('\u{feff}')
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&#8217;", "’")
        .replace("&#8216;", "‘")
        .replace("&#8211;", "–")
        .replace("&#8212;", "—")
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">");

    // Elimina etiquetas HTML residuales si vienen incrustadas en algún campo corto
    let mut no_tags = String::with_capacity(stripped.len());
    let mut in_tag = false;
    for ch in stripped.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                no_tags.push(' ');
            }
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }

    no_tags.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Convierte cadenas con tildes/diacríticos a ASCII minúsculas para comparaciones.
pub fn fold_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'à' | 'á' | 'â' | 'ä' | 'À' | 'Á' | 'Â' | 'Ä' => out.push('a'),
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => out.push('i'),
            'ò' | 'ó' | 'ô' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Ö' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => out.push('u'),
            'ç' | 'Ç' => out.push('c'),
            'ñ' | 'Ñ' => out.push('n'),
            '·' => {}
            '’' | '‘' | '´' | '`' => out.push('\''),
            _ => {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

/// Normaliza cualquier variante de nombre o slug municipal a los 5 municipios del Barcelonès.
/// Devuelve `None` si el municipio pertenece claramente a otra comarca (p. ej. Santa Coloma de Cervelló).
pub fn normalize_barcelones_municipality(raw: &str) -> Option<String> {
    let folded = fold_ascii(raw.trim());
    let slug: String = folded
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    if slug.is_empty() {
        return None;
    }

    if slug.contains("cervello") || slug.contains("farners") || slug.contains("queralt") {
        return None;
    }

    if slug == "barcelona" || slug.starts_with("barcelona ") {
        Some("Barcelona".to_string())
    } else if slug.contains("hospitalet") {
        Some("L'Hospitalet de Llobregat".to_string())
    } else if slug == "badalona" || slug.starts_with("badalona ") {
        Some("Badalona".to_string())
    } else if slug.contains("santa coloma") && (slug.contains("gramenet") || slug == "santa coloma") {
        Some("Santa Coloma de Gramenet".to_string())
    } else if slug.contains("sant adria") {
        Some("Sant Adrià de Besòs".to_string())
    } else {
        None
    }
}

/// Clasifica un evento en una taxonomía homogénea de tipos de actividad.
pub fn normalize_category(raw_category: Option<&str>, title: &str) -> String {
    let cat_folded = raw_category.map(fold_ascii).unwrap_or_default();
    let title_folded = fold_ascii(title);

    // 1. Primero comprobamos la categoría original (si es específica)
    if let Some(mapped) = classify_text(&cat_folded, false) {
        return mapped.to_string();
    }

    // 2. Si la categoría es vacía o genérica ("cultura", "actes diversos"...), inferimos por título
    if let Some(mapped) = classify_text(&title_folded, true) {
        return mapped.to_string();
    }

    // 3. Segundo pase combinando ambos textos para casos ambiguos
    let combined = format!("{} {}", cat_folded, title_folded);
    if let Some(mapped) = classify_text(&combined, true) {
        return mapped.to_string();
    }

    "Altres activitats".to_string()
}

fn classify_text(text: &str, is_title: bool) -> Option<&'static str> {
    if text.is_empty() {
        return None;
    }

    // Infantil y familiar (prioridad alta para "hora del conte", "infantil", etc.)
    if contains_any(
        text,
        &[
            "hora del conte",
            "contacontes",
            "conta contes",
            "infantil",
            "infants",
            "nadons",
            "en familia",
            "familiar",
            "titelles",
            "jocs en familia",
        ],
    ) {
        return Some("Infantil i familiar");
    }

    // Cine y audiovisual
    if contains_any(
        text,
        &[
            "cinema",
            "cineforum",
            "pel licula",
            "pellicula",
            "filmoteca",
            "curtmetratge",
            "audiovisual",
            "documental",
            "projeccio",
        ],
    ) {
        return Some("Cinema i audiovisual");
    }

    // Música y conciertos
    if contains_any(
        text,
        &[
            "concert",
            "musica",
            "musical",
            "opera",
            "jazz",
            "recital",
            "coral",
            "cantada",
            "nadales",
            "simfonic",
            "flamenc",
            "rock",
            "jam session",
            "audicio",
        ],
    ) {
        return Some("Música i concerts");
    }

    // Teatro y artes escénicas
    if contains_any(
        text,
        &[
            "teatre",
            "dansa",
            "circ",
            "magia",
            "arts esceniques",
            "monoleg",
            "cabaret",
            "improvisacio",
            "performance",
            "coreografi",
        ],
    ) || (!is_title && text == "escenari")
    {
        return Some("Teatre i arts escèniques");
    }

    // Exposiciones y museos
    if contains_any(
        text,
        &[
            "exposicio",
            "expos.",
            "museu",
            "arts visuals",
            "fotografia",
            "pintura",
            "escultura",
            "instal lacio",
            "galeria",
        ],
    ) {
        return Some("Exposicions i museus");
    }

    // Libros y lectura
    if contains_any(
        text,
        &[
            "club de lectura",
            "lectura",
            "llibre",
            "literatura",
            "literari",
            "poesia",
            "poetic",
            "narrativa",
            "novel la",
            "autor",
        ],
    ) {
        return Some("Llibres i lectura");
    }

    // Talleres y cursos
    if contains_any(
        text,
        &[
            "taller",
            "curs",
            "formacio",
            "manualitats",
            "workshop",
            "aprendre",
            "laboratori",
            "seminari practic",
        ],
    ) {
        return Some("Tallers i cursos");
    }

    // Charlas y conferencias
    if contains_any(
        text,
        &[
            "conferencia",
            "conferencies",
            "xerrada",
            "debat",
            "taula rodona",
            "col loqui",
            "jornada",
            "jornades",
            "congres",
            "sessions informatives",
            "tertulia",
            "presentacio",
        ],
    ) {
        return Some("Xerrades i conferències");
    }

    // Rutas y naturaleza
    if contains_any(
        text,
        &[
            "ruta",
            "rutes",
            "visita guiada",
            "visites guiades",
            "visita comentada",
            "itinerari",
            "passejada",
            "natura",
            "parc",
            "biodiversitat",
            "activitat a l'entorn",
            "excursio",
            "medi ambient",
            "portes obertes",
        ],
    ) {
        return Some("Rutes i natura");
    }

    // Cultura popular y fiestas
    if contains_any(
        text,
        &[
            "festa",
            "festes",
            "cultura popular",
            "castellers",
            "gegants",
            "sardanes",
            "correfoc",
            "fira",
            "fires",
            "mercat",
            "nadal",
            "cavalcada",
            "reis",
            "carnaval",
            "sant jordi",
            "commemoracio",
            "festival",
            "mostra",
        ],
    ) {
        return Some("Cultura popular i festes");
    }

    None
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

/// Detecta si un texto de precio o descripción indica gratuidad real.
pub fn text_indicates_free(raw: &str) -> bool {
    let f = fold_ascii(raw);
    if f.trim().is_empty() {
        return false;
    }
    // Si tiene "entrada general: <precio distinto de 0>", no es gratuito general
    if let Some(idx) = f.find("entrada general") {
        let tail = &f[idx..];
        let has_nonzero_digit = tail
            .chars()
            .take(35)
            .any(|c| c.is_ascii_digit() && c != '0');
        if has_nonzero_digit {
            return false;
        }
    }

    f.contains("gratuit")
        || f.contains("entrada lliure")
        || f.contains("acces lliure")
        || f.contains("de franc")
        || f.trim() == "0"
        || f.trim() == "0 €"
        || f.trim() == "0€"
}
