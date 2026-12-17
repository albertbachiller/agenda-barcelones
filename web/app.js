let allEvents = [];
let lastUpdatedAt = null;
let transientNotice = null;

const LIVE_CACHE_KEY = "agenda_barcelones_live_v1";
const LIVE_CACHE_MAX_AGE_MS = 12 * 60 * 60 * 1000; // 12 h

const listEl = document.getElementById("events-list");
const statusEl = document.getElementById("status");
const filterWhen = document.getElementById("filter-when");
const filterDate = document.getElementById("filter-date");
const filterCity = document.getElementById("filter-city");
const filterCategory = document.getElementById("filter-category");
const filterSearch = document.getElementById("filter-search");
const filterFree = document.getElementById("filter-free");
const resetBtn = document.getElementById("reset-filters");
const refreshBtn = document.getElementById("refresh-btn");
const refreshLabel = refreshBtn.querySelector(".refresh-label");

const MUNICIPALITY_ORDER = [
  "Barcelona",
  "L'Hospitalet de Llobregat",
  "Badalona",
  "Santa Coloma de Gramenet",
  "Sant Adrià de Besòs"
];

const CATEGORY_ORDER = [
  "Música i concerts",
  "Teatre i arts escèniques",
  "Exposicions i museus",
  "Cinema i audiovisual",
  "Infantil i familiar",
  "Cultura popular i festes",
  "Tallers i cursos",
  "Llibres i lectura",
  "Xerrades i conferències",
  "Rutes i natura",
  "Altres activitats"
];

async function init() {
  try {
    const todayStr = toLocalIsoDate(new Date());
    filterDate.value = todayStr;

    const [eventsRes, metaRes] = await Promise.all([
      fetch("eventos.json"),
      fetch("meta.json").catch(() => null)
    ]);

    if (!eventsRes.ok) throw new Error("No s'ha trobat eventos.json");
    const baseEvents = await eventsRes.json();

    if (metaRes && metaRes.ok) {
      const meta = await metaRes.json().catch(() => null);
      if (meta && meta.updated_at) {
        lastUpdatedAt = meta.updated_at;
      }
    }

    let combined = baseEvents;
    const cachedLive = loadCachedLiveOverlay(lastUpdatedAt);
    if (cachedLive) {
      combined = [...baseEvents, ...cachedLive.events];
      lastUpdatedAt = cachedLive.updated_at;
    }

    applyEventsUpdate(combined);
  } catch (err) {
    statusEl.textContent = "Error carregant eventos.json. Executa primer cargo run.";
    console.error(err);
  }
}

function applyEventsUpdate(rawEvents) {
  const todayStr = toLocalIsoDate(new Date());
  const deduped = deduplicateClientSide(rawEvents);
  deduped.sort((a, b) => {
    const effA = a.start_date < todayStr ? todayStr : a.start_date;
    const effB = b.start_date < todayStr ? todayStr : b.start_date;
    if (effA !== effB) return effA.localeCompare(effB);
    const ongoingA = a.start_date < todayStr ? 1 : 0;
    const ongoingB = b.start_date < todayStr ? 1 : 0;
    if (ongoingA !== ongoingB) return ongoingA - ongoingB;
    if (a.start_date !== b.start_date) return a.start_date.localeCompare(b.start_date);
    return (a.title || "").localeCompare(b.title || "", "ca");
  });

  allEvents = deduped;
  populateCities(allEvents);
  populateCategories(allEvents);
  render();
}

/**
 * Recarga híbrida:
 * 1) Si el servidor Rust está activo (`cargo run -- --serve`), llama a `POST /api/refresh`
 *    y ejecuta las 5+ fuentes completas en servidor.
 * 2) Si está alojado como estático (p. ej. GitHub Pages), descarga `eventos.json` sin caché
 *    y consulta en directo las APIs públicas con CORS desde el navegador, fusionando novedades.
 */
async function refreshLatestEvents() {
  if (refreshBtn.disabled) return;
  setRefreshingState(true);
  const previousCount = allEvents.length;

  try {
    // Intento 1: endpoint del servidor Rust
    const serverResult = await tryServerRefresh();
    if (serverResult) {
      clearCachedLiveOverlay();
      lastUpdatedAt = serverResult.meta?.updated_at || new Date().toISOString();
      const diff = Math.max(0, serverResult.events.length - previousCount);
      transientNotice = diff > 0
        ? `+${diff} novetats trobades`
        : "Fonts al dia";
      applyEventsUpdate(serverResult.events);
      scheduleClearNotice();
      return;
    }

    // Intento 2: modo estático (GitHub Pages) -> recarga JSON sin caché + consulta CORS en vivo
    const bust = `t=${Date.now()}`;
    const [freshJsonRes, freshMetaRes, liveDelta] = await Promise.all([
      fetch(`eventos.json?${bust}`, { cache: "no-store" }),
      fetch(`meta.json?${bust}`, { cache: "no-store" }).catch(() => null),
      fetchLivePublicSources()
    ]);

    const baseEvents = freshJsonRes.ok ? await freshJsonRes.json() : allEvents;
    if (freshMetaRes && freshMetaRes.ok) {
      const m = await freshMetaRes.json().catch(() => null);
      if (m?.updated_at) lastUpdatedAt = m.updated_at;
    }

    const nowIso = new Date().toISOString();
    if (liveDelta.length > 0) {
      saveCachedLiveOverlay(nowIso, liveDelta);
      lastUpdatedAt = nowIso;
    }

    const merged = deduplicateClientSide([...baseEvents, ...liveDelta]);
    const diff = Math.max(0, merged.length - previousCount);
    transientNotice = diff > 0
      ? `+${diff} novetats afegides`
      : " Tot actualitzat";
    applyEventsUpdate(merged);
    scheduleClearNotice();
  } catch (err) {
    console.error("Error actualitzant fonts:", err);
    transientNotice = "No s'ha pogut connectar amb les fonts";
    render();
    scheduleClearNotice();
  } finally {
    setRefreshingState(false);
  }
}

async function tryServerRefresh() {
  try {
    const res = await fetch("api/refresh", {
      method: "POST",
      headers: { Accept: "application/json" },
      cache: "no-store"
    });
    if (!res.ok) return null;
    const ct = res.headers.get("content-type") || "";
    if (!ct.includes("application/json")) return null;
    const data = await res.json();
    if (data && data.ok && Array.isArray(data.events)) {
      return data;
    }
    return null;
  } catch (_) {
    return null;
  }
}

async function fetchLivePublicSources() {
  const todayStr = toLocalIsoDate(new Date());
  const tasks = [
    fetchLiveGencat(todayStr),
    fetchLiveOpenDataBcn(todayStr),
    fetchLiveEsdeveniments(todayStr)
  ];

  const settled = await Promise.allSettled(tasks);
  const collected = [];
  for (const r of settled) {
    if (r.status === "fulfilled" && Array.isArray(r.value)) {
      collected.push(...r.value);
    }
  }
  return collected;
}

async function fetchWithTimeout(url, timeoutMs = 10000) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    return await fetch(url, { signal: ctrl.signal, cache: "no-store" });
  } finally {
    clearTimeout(timer);
  }
}

async function fetchLiveGencat(todayStr) {
  const where = encodeURIComponent(
    `comarca = 'agenda:ubicacions/barcelona/barcelones' AND data_fi >= '${todayStr}T00:00:00'`
  );
  const url = `https://analisi.transparenciacatalunya.cat/resource/rhpv-yr4f.json?$where=${where}&$order=data_inici%20ASC&$limit=500`;
  const res = await fetchWithTimeout(url);
  if (!res.ok) return [];
  const rows = await res.json();
  if (!Array.isArray(rows)) return [];

  const out = [];
  for (const raw of rows) {
    const title = cleanTextClient(raw.denominaci);
    const start = (raw.data_inici || "").slice(0, 10);
    if (!title || start.length < 10) continue;
    const end = raw.data_fi ? raw.data_fi.slice(0, 10) : null;
    if (start < "2026-01-01" && end && end > "2027-12-31") continue;

    const locSlug = (raw.municipi || raw.comarca_i_municipi || "").split("/").pop() || "";
    const municipality = normalizeMunicipalityClient(locSlug) || "Barcelona";
    const rawCat = (raw.tags_categor_es || "")
      .split(",")
      .map(s => s.split("/").pop().replace(/-/g, " "))
      .join(", ");
    const category = normalizeCategoryClient(rawCat, title);
    const isFree = String(raw.gratuita || "").trim().toLowerCase().startsWith("s");
    const link = firstValidUrl(raw.enlla_os) || firstValidUrl(raw.linkbotoentrades);

    out.push({
      id: `gencat_${raw.codi || `${title}_${start}`}`,
      title,
      start_date: start,
      end_date: end,
      municipality,
      venue: cleanTextClient(raw.espai) || null,
      category,
      is_free: isFree,
      url: link,
      source: "gencat"
    });
  }
  return out;
}

async function fetchLiveOpenDataBcn(todayStr) {
  const resourceId = "3abb2414-1ee0-446e-9c25-380e938adb73"; // agenda-cultural datastore
  const url = `https://opendata-ajuntament.barcelona.cat/data/api/3/action/datastore_search?resource_id=${resourceId}&limit=300`;
  const res = await fetchWithTimeout(url);
  if (!res.ok) return [];
  const data = await res.json();
  const records = data?.result?.records;
  if (!Array.isArray(records)) return [];

  const out = [];
  for (const r of records) {
    const title = cleanTextClient(r.name || r.title);
    const start = String(r.start_date || "").slice(0, 10);
    if (!title || start.length < 10) continue;
    const end = r.end_date ? String(r.end_date).slice(0, 10) : null;
    if (end && end < todayStr) continue;
    if (!end && start < todayStr) continue;

    const inst = cleanTextClient(r.institution_name);
    const road = cleanTextClient(r.addresses_road_name);
    const dist = cleanTextClient(r.addresses_district_name);
    const venue = inst
      ? (dist && !inst.includes(dist) ? `${inst} (${dist})` : inst)
      : (road && dist ? `${road} (${dist})` : (road || dist || null));

    const category = normalizeCategoryClient(r.secondary_filters_name || "", title);
    const tt = normalizeKey(r.timetable || "");
    const hasPaidGeneral = /entrada general\s*[1-9]/.test(tt);
    const isFree = !hasPaidGeneral && (tt.includes("gratuit") || tt.includes("entrada lliure"));
    const idClean = cleanTextClient(r.register_id || r._id || `${title}_${start}`);

    out.push({
      id: `bcn_${idClean}`,
      title,
      start_date: start,
      end_date: end,
      municipality: "Barcelona",
      venue,
      category,
      is_free: isFree,
      url: firstValidUrl(r.url || r.values_value),
      source: "opendata_bcn"
    });
  }
  return out;
}

async function fetchLiveEsdeveniments(todayStr) {
  const url = "https://www.esdeveniments.cat/api/events?place=barcelones&size=100";
  const res = await fetchWithTimeout(url, 8000);
  if (!res.ok) return [];
  const data = await res.json();
  if (!Array.isArray(data?.content)) return [];

  const out = [];
  for (const ev of data.content) {
    const title = cleanTextClient(ev.title);
    const start = String(ev.startDate || "").slice(0, 10);
    if (!title || start.length < 10) continue;
    const end = ev.endDate ? String(ev.endDate).slice(0, 10) : null;
    if ((end || start) < todayStr) continue;

    const municipality = normalizeMunicipalityClient(ev.city?.name || "") || "Barcelona";
    const rawCat = (ev.categories || []).map(c => c.name || "").join(", ");
    const category = normalizeCategoryClient(rawCat, title);
    const descNorm = normalizeKey(ev.description || "");
    const isFree = descNorm.includes("gratuit") || descNorm.includes("entrada lliure");
    const link = firstValidUrl(ev.url) || (ev.slug ? `https://www.esdeveniments.cat/${ev.slug}` : null);

    out.push({
      id: `esdev_${ev.id || `${title}_${start}`}`,
      title,
      start_date: start,
      end_date: end,
      municipality,
      venue: cleanTextClient(ev.location) || null,
      category,
      is_free: isFree,
      url: link,
      source: "esdeveniments"
    });
  }
  return out;
}

function setRefreshingState(loading) {
  refreshBtn.disabled = loading;
  refreshBtn.classList.toggle("is-loading", loading);
  refreshLabel.textContent = loading ? "Actualitzant..." : "Actualitzar ara";
  if (loading) {
    statusEl.textContent = "Consultant últimes novetats a les fonts...";
  }
}

function scheduleClearNotice() {
  setTimeout(() => {
    transientNotice = null;
    renderStatusOnly();
  }, 5000);
}

function saveCachedLiveOverlay(updatedAt, events) {
  try {
    localStorage.setItem(
      LIVE_CACHE_KEY,
      JSON.stringify({ updated_at: updatedAt, saved_ms: Date.now(), events })
    );
  } catch (_) {}
}

function loadCachedLiveOverlay(baseUpdatedAt) {
  try {
    const raw = localStorage.getItem(LIVE_CACHE_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    if (!parsed || !Array.isArray(parsed.events)) return null;
    if (Date.now() - (parsed.saved_ms || 0) > LIVE_CACHE_MAX_AGE_MS) {
      localStorage.removeItem(LIVE_CACHE_KEY);
      return null;
    }
    if (baseUpdatedAt && parsed.updated_at && new Date(baseUpdatedAt) >= new Date(parsed.updated_at)) {
      localStorage.removeItem(LIVE_CACHE_KEY);
      return null;
    }
    return parsed;
  } catch (_) {
    return null;
  }
}

function clearCachedLiveOverlay() {
  try {
    localStorage.removeItem(LIVE_CACHE_KEY);
  } catch (_) {}
}

function cleanTextClient(val) {
  if (!val) return "";
  return String(val)
    .replace(/^\uFEFF/, "")
    .replace(/<[^>]*>/g, " ")
    .replace(/&quot;/g, '"')
    .replace(/&#0?39;/g, "'")
    .replace(/&amp;/g, "&")
    .replace(/&nbsp;/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function firstValidUrl(raw) {
  if (!raw) return null;
  for (const part of String(raw).split(/[\s,]+/)) {
    const t = part.trim();
    if (t.startsWith("https://") || t.startsWith("http://")) return t;
  }
  return null;
}

function normalizeMunicipalityClient(raw) {
  const s = normalizeKey(raw);
  if (!s || s.includes("cervello")) return null;
  if (s === "barcelona" || s.startsWith("barcelona ")) return "Barcelona";
  if (s.includes("hospitalet")) return "L'Hospitalet de Llobregat";
  if (s === "badalona" || s.startsWith("badalona ")) return "Badalona";
  if (s.includes("santa coloma")) return "Santa Coloma de Gramenet";
  if (s.includes("sant adria")) return "Sant Adrià de Besòs";
  return null;
}

function normalizeCategoryClient(rawCat, title) {
  const text = `${normalizeKey(rawCat)} ${normalizeKey(title)}`;
  if (/hora del conte|contacontes|infantil|infants|nadons|en familia|familiar|titelles/.test(text)) {
    return "Infantil i familiar";
  }
  if (/cinema|cineforum|pellicula|pel licula|filmoteca|curtmetratge|audiovisual|documental|projeccio/.test(text)) {
    return "Cinema i audiovisual";
  }
  if (/concert|musica|musical|opera|jazz|recital|coral|cantada|nadales|simfonic|flamenc|rock/.test(text)) {
    return "Música i concerts";
  }
  if (/teatre|dansa|circ|magia|arts esceniques|monoleg|cabaret|performance/.test(text)) {
    return "Teatre i arts escèniques";
  }
  if (/exposicio|museu|arts visuals|fotografia|pintura|escultura|galeria/.test(text)) {
    return "Exposicions i museus";
  }
  if (/club de lectura|lectura|llibre|literatura|literari|poesia/.test(text)) {
    return "Llibres i lectura";
  }
  if (/taller|curs|formacio|manualitats|workshop|laboratori/.test(text)) {
    return "Tallers i cursos";
  }
  if (/conferencia|conferencies|xerrada|debat|taula rodona|jornada|jornades|congres|presentacio/.test(text)) {
    return "Xerrades i conferències";
  }
  if (/ruta|rutes|visita guiada|visites guiades|itinerari|passejada|natura|parc|portes obertes/.test(text)) {
    return "Rutes i natura";
  }
  if (/festa|festes|cultura popular|castellers|gegants|sardanes|fira|fires|mercat|nadal|cavalcada|carnaval|festival|mostra/.test(text)) {
    return "Cultura popular i festes";
  }
  return "Altres activitats";
}

function deduplicateClientSide(events) {
  const seen = new Map();
  for (const ev of events) {
    const normTitle = normalizeKey(ev.title || "");
    const normCity = normalizeKey(ev.municipality || "");
    const key = `${normCity}|${ev.start_date || ""}|${normTitle}`;
    if (!seen.has(key)) {
      seen.set(key, {
        ...ev,
        category: ev.category && ev.category.trim() ? ev.category.trim() : "Altres activitats"
      });
    } else {
      const prev = seen.get(key);
      if (!prev.venue && ev.venue) prev.venue = ev.venue;
      if (!prev.url && ev.url) prev.url = ev.url;
      if (!prev.end_date && ev.end_date) prev.end_date = ev.end_date;
      if (ev.is_free) prev.is_free = true;
      if (prev.category === "Altres activitats" && ev.category && ev.category !== "Altres activitats") {
        prev.category = ev.category;
      }
    }
  }
  return Array.from(seen.values());
}

function normalizeKey(str) {
  return String(str)
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, " ")
    .trim();
}

function populateCities(events) {
  const prevValue = filterCity.value;
  filterCity.innerHTML = `<option value="all">Tot el Barcelonès</option>`;

  const counts = new Map();
  for (const e of events) {
    if (!e.municipality) continue;
    counts.set(e.municipality, (counts.get(e.municipality) || 0) + 1);
  }

  const cities = [...counts.keys()].sort((a, b) => {
    const ia = MUNICIPALITY_ORDER.indexOf(a);
    const ib = MUNICIPALITY_ORDER.indexOf(b);
    if (ia !== -1 && ib !== -1) return ia - ib;
    if (ia !== -1) return -1;
    if (ib !== -1) return 1;
    return a.localeCompare(b, "ca");
  });

  for (const city of cities) {
    const opt = document.createElement("option");
    opt.value = city;
    opt.textContent = `${city} (${counts.get(city)})`;
    filterCity.appendChild(opt);
  }

  if (counts.has(prevValue)) {
    filterCity.value = prevValue;
  }
}

function populateCategories(events) {
  const prevValue = filterCategory.value;
  filterCategory.innerHTML = `<option value="all">Tots els tipus</option>`;

  const counts = new Map();
  for (const e of events) {
    const cat = e.category || "Altres activitats";
    counts.set(cat, (counts.get(cat) || 0) + 1);
  }

  const cats = [...counts.keys()].sort((a, b) => {
    const ia = CATEGORY_ORDER.indexOf(a);
    const ib = CATEGORY_ORDER.indexOf(b);
    if (ia !== -1 && ib !== -1) return ia - ib;
    if (ia !== -1) return -1;
    if (ib !== -1) return 1;
    return a.localeCompare(b, "ca");
  });

  for (const cat of cats) {
    const opt = document.createElement("option");
    opt.value = cat;
    opt.textContent = `${cat} (${counts.get(cat)})`;
    filterCategory.appendChild(opt);
  }

  if (counts.has(prevValue)) {
    filterCategory.value = prevValue;
  }
}

function toLocalIsoDate(date) {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

function addDays(baseDate, days) {
  const d = new Date(baseDate.getFullYear(), baseDate.getMonth(), baseDate.getDate() + days);
  return toLocalIsoDate(d);
}

function getWeekendRange(now) {
  const dow = now.getDay();
  if (dow === 0) {
    const today = toLocalIsoDate(now);
    return [today, today];
  }
  if (dow === 6) {
    return [toLocalIsoDate(now), addDays(now, 1)];
  }
  if (dow === 5) {
    return [toLocalIsoDate(now), addDays(now, 2)];
  }
  const daysUntilSat = 6 - dow;
  return [addDays(now, daysUntilSat), addDays(now, daysUntilSat + 1)];
}

function matchesDateRange(event, rangeStart, rangeEnd) {
  const evStart = event.start_date;
  const evEnd = event.end_date || event.start_date;
  return evStart <= rangeEnd && evEnd >= rangeStart;
}

let lastFilteredCount = 0;

function renderStatusOnly() {
  const countPart =
    lastFilteredCount === allEvents.length
      ? `${lastFilteredCount} activitats disponibles`
      : `${lastFilteredCount} de ${allEvents.length} activitats`;

  const syncPart = lastUpdatedAt ? ` · Actualitzat ${formatSyncTime(lastUpdatedAt)}` : "";
  const noticePart = transientNotice ? ` · ${transientNotice}` : "";
  statusEl.textContent = `${countPart}${syncPart}${noticePart}`;
}

function formatSyncTime(iso) {
  const dt = new Date(iso);
  if (Number.isNaN(dt.getTime())) return "";
  const now = new Date();
  const hh = String(dt.getHours()).padStart(2, "0");
  const mm = String(dt.getMinutes()).padStart(2, "0");
  if (toLocalIsoDate(dt) === toLocalIsoDate(now)) {
    return `avui a les ${hh}:${mm}`;
  }
  const months = ["gen.", "febr.", "març", "abr.", "maig", "juny", "jul.", "ag.", "set.", "oct.", "nov.", "des."];
  return `${dt.getDate()} ${months[dt.getMonth()]} ${hh}:${mm}`;
}

function render() {
  const when = filterWhen.value;
  const city = filterCity.value;
  const category = filterCategory.value;
  const query = normalizeKey(filterSearch.value);
  const freeOnly = filterFree.checked;

  filterDate.hidden = when !== "custom";

  const hasNonDefaultFilters =
    when !== "week" ||
    city !== "all" ||
    category !== "all" ||
    query.length > 0 ||
    freeOnly;
  resetBtn.hidden = !hasNonDefaultFilters;

  const now = new Date();
  const todayStr = toLocalIsoDate(now);
  const tomorrowStr = addDays(now, 1);
  const weekStr = addDays(now, 7);
  const monthStr = addDays(now, 30);
  const [weekendStart, weekendEnd] = getWeekendRange(now);
  const customDateStr = filterDate.value || todayStr;

  const filtered = allEvents.filter(e => {
    if (city !== "all" && e.municipality !== city) return false;
    if (category !== "all" && e.category !== category) return false;
    if (freeOnly && !e.is_free) return false;

    if (query) {
      const haystack = normalizeKey(`${e.title} ${e.venue || ""} ${e.municipality || ""}`);
      if (!haystack.includes(query)) return false;
    }

    switch (when) {
      case "today":
        return matchesDateRange(e, todayStr, todayStr);
      case "tomorrow":
        return matchesDateRange(e, tomorrowStr, tomorrowStr);
      case "weekend":
        return matchesDateRange(e, weekendStart, weekendEnd);
      case "week":
        return matchesDateRange(e, todayStr, weekStr);
      case "month":
        return matchesDateRange(e, todayStr, monthStr);
      case "custom":
        return matchesDateRange(e, customDateStr, customDateStr);
      case "all":
      default:
        return (e.end_date || e.start_date) >= todayStr;
    }
  });

  lastFilteredCount = filtered.length;
  renderStatusOnly();

  if (filtered.length === 0) {
    listEl.innerHTML = `<div class="empty-state">No s'han trobat activitats amb aquests filtres.</div>`;
    return;
  }

  const MAX_RENDER = 400;
  const visible = filtered.slice(0, MAX_RENDER);

  listEl.innerHTML = visible.map(e => {
    const safeUrl = sanitizeUrl(e.url);
    const cat = e.category || "Altres activitats";
    const catClass = categoryClass(cat);
    const dateLabel = formatDateRange(e.start_date, e.end_date);

    return `
      <article class="card">
        <div class="card-meta">
          <span class="badge ${catClass}">${escapeHtml(cat)}</span>
          ${e.is_free ? `<span class="badge free">Gratuït</span>` : ""}
          <span class="date-pill">${escapeHtml(dateLabel)}</span>
        </div>
        <h2>${escapeHtml(e.title)}</h2>
        <p class="card-info">
          <span class="city-tag">${escapeHtml(e.municipality)}</span>${e.venue ? " · " + escapeHtml(e.venue) : ""}
        </p>
        ${safeUrl ? `<a href="${escapeHtml(safeUrl)}" target="_blank" rel="noopener noreferrer">Més informació →</a>` : ""}
      </article>
    `;
  }).join("");
}

function categoryClass(category) {
  if (category.startsWith("Música")) return "cat-musica";
  if (category.startsWith("Teatre")) return "cat-teatre";
  if (category.startsWith("Exposicions")) return "cat-exposicions";
  if (category.startsWith("Cinema")) return "cat-cinema";
  if (category.startsWith("Llibres")) return "cat-llibres";
  if (category.startsWith("Tallers")) return "cat-tallers";
  if (category.startsWith("Xerrades")) return "cat-xerrades";
  if (category.startsWith("Infantil")) return "cat-infantil";
  if (category.startsWith("Cultura")) return "cat-cultura";
  if (category.startsWith("Rutes")) return "cat-rutes";
  return "cat-altres";
}

function formatDateRange(start, end) {
  const s = formatShortDate(start);
  if (!end || end === start) return s;
  return `${s} → ${formatShortDate(end)}`;
}

function formatShortDate(iso) {
  if (!iso || iso.length < 10) return iso || "";
  const [y, m, d] = iso.slice(0, 10).split("-");
  const months = ["gen.", "febr.", "març", "abr.", "maig", "juny", "jul.", "ag.", "set.", "oct.", "nov.", "des."];
  const mi = parseInt(m, 10) - 1;
  if (mi < 0 || mi > 11) return iso;
  return `${parseInt(d, 10)} ${months[mi]} ${y}`;
}

function sanitizeUrl(url) {
  if (!url) return null;
  const trimmed = String(url).trim();
  if (trimmed.startsWith("https://") || trimmed.startsWith("http://")) {
    return trimmed;
  }
  return null;
}

function escapeHtml(str) {
  return String(str).replace(/[&<>"']/g, m => ({
    "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"
  }[m]));
}

[filterWhen, filterDate, filterCity, filterCategory, filterFree].forEach(el =>
  el.addEventListener("change", render)
);
filterSearch.addEventListener("input", render);
refreshBtn.addEventListener("click", refreshLatestEvents);

resetBtn.addEventListener("click", () => {
  filterWhen.value = "week";
  filterCity.value = "all";
  filterCategory.value = "all";
  filterSearch.value = "";
  filterFree.checked = false;
  render();
});

init();
