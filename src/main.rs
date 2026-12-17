mod dedup;
mod models;
mod normalize;
mod server;
mod sources;

use models::{Event, SyncMeta};
use reqwest::Client;
use std::fs;
use std::path::Path;

pub struct CollectionOutput {
    pub events: Vec<Event>,
    pub meta: SyncMeta,
}

pub fn build_http_client() -> Client {
    reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (compatible; AgendaBarcelones/2.0)")
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .expect("Error creando cliente HTTP")
}

/// Ejecuta todas las fuentes en paralelo, deduplica, ordena y guarda `web/eventos.json` y `web/meta.json`.
pub async fn collect_and_save(client: &Client) -> Result<CollectionOutput, String> {
    println!("Recolectando agenda cultural del Barcelonès desde múltiples fuentes...");
    let (gencat_res, bcn_res, diba_res, esdev_res, amb_res, salas_events, tm_res, ical_events) =
        tokio::join!(
            sources::gencat::fetch_gencat(client),
            sources::opendata_bcn::fetch_opendata_bcn(client),
            sources::diba::fetch_diba(client),
            sources::esdeveniments::fetch_esdeveniments(client),
            sources::amb::fetch_amb(client),
            sources::salas_conciertos::fetch_salas_conciertos(client),
            sources::ticketmaster::fetch_ticketmaster(client),
            sources::ical::fetch_ical(client),
        );

    let mut all_events = Vec::new();

    match gencat_res {
        Ok(events) => {
            println!("  -> {:4} eventos de Agenda Cultural Gencat", events.len());
            all_events.extend(events);
        }
        Err(e) => eprintln!("  Aviso Gencat: {}", e),
    }

    match diba_res {
        Ok(events) => {
            println!(
                "  -> {:4} eventos de Diputació de Barcelona (Biblioteques, Teatres, Museus, Parcs)",
                events.len()
            );
            all_events.extend(events);
        }
        Err(e) => eprintln!("  Aviso DIBA: {}", e),
    }

    match bcn_res {
        Ok(events) => {
            println!("  -> {:4} eventos de Open Data BCN", events.len());
            all_events.extend(events);
        }
        Err(e) => eprintln!("  Aviso Open Data BCN: {}", e),
    }

    match esdev_res {
        Ok(events) => {
            println!("  -> {:4} eventos de Esdeveniments.cat", events.len());
            all_events.extend(events);
        }
        Err(e) => eprintln!("  Aviso Esdeveniments.cat: {}", e),
    }

    match amb_res {
        Ok(events) => {
            println!("  -> {:4} eventos de Open Data AMB (Parcs i Platges)", events.len());
            all_events.extend(events);
        }
        Err(e) => eprintln!("  Aviso AMB: {}", e),
    }

    if !salas_events.is_empty() {
        println!(
            "  -> {:4} conciertos directos de Salas BCN (Apolo, Razzmatazz, Jamboree, Paral·lel 62, Heliogàbal, Curtcircuit)",
            salas_events.len()
        );
        all_events.extend(salas_events);
    }

    match tm_res {
        Ok(Some(events)) => {
            println!("  -> {:4} eventos de Ticketmaster", events.len());
            all_events.extend(events);
        }
        Ok(None) => {}
        Err(e) => eprintln!("  Aviso Ticketmaster: {}", e),
    }

    if !ical_events.is_empty() {
        println!("  -> {:4} eventos de calendarios iCal", ical_events.len());
        all_events.extend(ical_events);
    }

    let raw_count = all_events.len();
    let mut unique_events = dedup::deduplicate_events(all_events);
    let merged_duplicates = raw_count.saturating_sub(unique_events.len());

    if unique_events.is_empty() {
        return Err(
            "No se obtuvieron eventos de ninguna fuente; se conserva web/eventos.json sin sobrescribir."
                .to_string(),
        );
    }

    println!(
        "Deduplicación completada: {} eventos únicos ({} duplicados entre fuentes fusionados).",
        unique_events.len(),
        merged_duplicates
    );

    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    unique_events.sort_by(|a, b| {
        let eff_a = if a.start_date < today {
            today.as_str()
        } else {
            a.start_date.as_str()
        };
        let eff_b = if b.start_date < today {
            today.as_str()
        } else {
            b.start_date.as_str()
        };
        let ongoing_a = a.start_date < today;
        let ongoing_b = b.start_date < today;

        eff_a
            .cmp(eff_b)
            .then_with(|| ongoing_a.cmp(&ongoing_b))
            .then_with(|| a.start_date.cmp(&b.start_date))
            .then_with(|| a.title.cmp(&b.title))
    });

    let meta = SyncMeta {
        updated_at: chrono::Local::now().to_rfc3339(),
        total_events: unique_events.len(),
        merged_duplicates,
    };

    let output_path = Path::new("web/eventos.json");
    let json = serde_json::to_string_pretty(&unique_events)
        .map_err(|e| format!("Error serializando eventos.json: {}", e))?;
    fs::write(output_path, json)
        .map_err(|e| format!("Error escribiendo web/eventos.json: {}", e))?;

    let meta_path = Path::new("web/meta.json");
    let meta_json = serde_json::to_string_pretty(&meta)
        .map_err(|e| format!("Error serializando meta.json: {}", e))?;
    fs::write(meta_path, meta_json)
        .map_err(|e| format!("Error escribiendo web/meta.json: {}", e))?;

    println!(
        "Listo: {} eventos guardados en {}",
        unique_events.len(),
        output_path.display()
    );

    Ok(CollectionOutput {
        events: unique_events,
        meta,
    })
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let serve_mode = args.iter().any(|a| a == "--serve" || a == "serve" || a == "-s");

    let port = parse_port(&args)
        .or_else(|| std::env::var("PORT").ok().and_then(|p| p.parse().ok()))
        .unwrap_or(8080);

    let client = build_http_client();

    if serve_mode {
        if let Err(e) = server::run_server(client, port).await {
            eprintln!("Error en servidor: {}", e);
            std::process::exit(1);
        }
    } else if let Err(e) = collect_and_save(&client).await {
        eprintln!("Error: {}", e);
        std::process::exit(1);
    }
}

fn parse_port(args: &[String]) -> Option<u16> {
    for (i, arg) in args.iter().enumerate() {
        if (arg == "--port" || arg == "-p") && i + 1 < args.len() {
            if let Ok(p) = args[i + 1].parse::<u16>() {
                return Some(p);
            }
        } else if let Some(val) = arg.strip_prefix("--port=") {
            if let Ok(p) = val.parse::<u16>() {
                return Some(p);
            }
        }
    }
    None
}
