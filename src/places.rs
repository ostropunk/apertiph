//! Place names from a picture's GPS position: the nearest town from GeoNames' list of towns of
//! 5,000 people or more (`data/places.tsv`, CC BY 4.0, shipped inside Apertiph: offline), or, when
//! chosen, OpenStreetMap's Nominatim online (ODbL; answers kept in the library).

use std::sync::LazyLock;

/// A town further than this from the picture isn't its place (at sea, in the wilds).
const NEAR_KM: f64 = 50.0;

/// A place's name, and its country's code (ISO 3166-1).
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceName {
    pub town: String,
    pub country: String,
}

struct Town {
    lat: f64,
    lon: f64,
    name: &'static str,
    country: &'static str,
    /// How far around it is the town (from its population): a big city's parts that the list
    /// has as towns of their own are the city.
    reach_km: f64,
}

/// The towns, by latitude.
static TOWNS: LazyLock<Vec<Town>> = LazyLock::new(|| {
    let mut towns: Vec<Town> = include_str!("../data/places.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut f = l.split('\t');
            let name = f.next()?;
            let lat = f.next()?.parse().ok()?;
            let lon = f.next()?.parse().ok()?;
            let country = f.next()?;
            let people: f64 = f.next().and_then(|p| p.parse().ok()).unwrap_or(0.0);
            Some(Town { lat, lon, name, country, reach_km: 0.008 * people.sqrt() })
        })
        .collect();
    towns.sort_by(|a, b| a.lat.total_cmp(&b.lat));
    towns
});

/// The distance in km between two positions (haversine).
fn km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let dla = la2 - la1;
    let dlo = (b.1 - a.1).to_radians();
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().asin()
}

/// The town at (lat, lon): the biggest whose reach it is in,
/// else the nearest within 50 km.
pub fn nearest(lat: f64, lon: f64) -> Option<PlaceName> {
    let towns = &*TOWNS;
    // Only towns within NEAR_KM north or south (a degree of latitude is 111 km).
    let span = NEAR_KM / 111.0;
    let first = towns.partition_point(|t| t.lat < lat - span);
    let near: Vec<(f64, &Town)> = towns[first..]
        .iter()
        .take_while(|t| t.lat <= lat + span)
        .map(|t| (km((lat, lon), (t.lat, t.lon)), t))
        .filter(|(d, _)| *d <= NEAR_KM)
        .collect();
    let within =
        near.iter().filter(|(d, t)| *d <= t.reach_km).max_by(|a, b| a.1.reach_km.total_cmp(&b.1.reach_km));
    within
        .or_else(|| near.iter().min_by(|a, b| a.0.total_cmp(&b.0)))
        .map(|(_, t)| PlaceName { town: t.name.to_string(), country: t.country.to_string() })
}

/// The place of a position: Nominatim's answer when looking up online is chosen (kept in the
/// library; one question a second at most, as its terms ask), else, and when that fails, the
/// nearest town here. (`look_up_online`: the setting, read once by the caller.)
pub fn place(conn: &rusqlite::Connection, lat: f64, lon: f64, look_up_online: bool) -> Option<PlaceName> {
    if look_up_online {
        if let Some(p) = online(conn, lat, lon) {
            return Some(p);
        }
    }
    nearest(lat, lon)
}

/// Positions are kept to 3 decimals (about 100 m).
fn key(v: f64) -> i64 {
    (v * 1000.0).round() as i64
}

fn online(conn: &rusqlite::Connection, lat: f64, lon: f64) -> Option<PlaceName> {
    use rusqlite::OptionalExtension;
    let (klat, klon) = (key(lat), key(lon));
    let kept: Option<PlaceName> = conn
        .query_row("SELECT name, country FROM places WHERE lat = ?1 AND lon = ?2", [klat, klon], |r| {
            Ok(PlaceName { town: r.get(0)?, country: r.get(1)? })
        })
        .optional()
        .ok()
        .flatten();
    if kept.is_some() {
        return kept;
    }
    let found = ask_nominatim(klat as f64 / 1000.0, klon as f64 / 1000.0)?;
    let _ = conn.execute(
        "INSERT OR REPLACE INTO places (lat, lon, name, country) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![klat, klon, found.town, found.country],
    );
    Some(found)
}

/// One question to Nominatim, at least a second after the last; after a refusal (429 and
/// such) no more this session.
fn ask_nominatim(lat: f64, lon: f64) -> Option<PlaceName> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    static REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if REFUSED.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = *last {
        let wait = Duration::from_millis(1100).saturating_sub(t.elapsed());
        std::thread::sleep(wait);
    }
    *last = Some(Instant::now());
    let lang = crate::lang::code();
    let url = format!(
        "https://nominatim.openstreetmap.org/reverse?format=jsonv2&zoom=10&lat={lat}&lon={lon}&accept-language={lang}"
    );
    let out = std::process::Command::new("curl")
        .args(["-sS", "--max-time", "10", "-w", "\n%{http_code}", "-A"])
        .arg(concat!("Apertiph/", env!("CARGO_PKG_VERSION"), " (picture organiser)"))
        .arg(&url)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n')?;
    if code != "200" {
        gtk::glib::g_warning!("apertiph", "Nominatim answered {code}: no more questions this session");
        REFUSED.store(true, std::sync::atomic::Ordering::Relaxed);
        return None;
    }
    parse_nominatim(body)
}

/// The town (city, town, village…) and country code in Nominatim's answer.
fn parse_nominatim(body: &str) -> Option<PlaceName> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let a = v.get("address")?;
    let name = ["city", "town", "village", "municipality", "hamlet", "suburb", "county"]
        .iter()
        .find_map(|k| a.get(k).and_then(|n| n.as_str()))?;
    let country = a.get("country_code").and_then(|c| c.as_str()).unwrap_or_default().to_uppercase();
    Some(PlaceName { town: name.to_string(), country })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(town: &str, country: &str) -> Option<PlaceName> {
        Some(PlaceName { town: town.into(), country: country.into() })
    }

    #[test]
    fn finds_the_nearest_town() {
        assert_eq!(nearest(59.8586, 17.6389), named("Uppsala", "SE"));
        assert_eq!(nearest(48.8584, 2.2945), named("Paris", "FR")); // the Eiffel Tower
        // A small town near a big city is itself.
        assert_eq!(nearest(59.6195, 17.7238), named("Sigtuna", "SE"));
        // The middle of the Atlantic: no town.
        assert_eq!(nearest(30.0, -40.0), None);
    }

    #[test]
    fn reads_nominatim() {
        let body = r#"{"address":{"town":"Sigtuna","municipality":"Sigtuna kommun","country_code":"se"}}"#;
        assert_eq!(parse_nominatim(body), named("Sigtuna", "SE"));
        assert_eq!(parse_nominatim(r#"{"error":"Unable to geocode"}"#), None);
    }
}
