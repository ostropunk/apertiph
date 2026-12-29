//! Place names from a picture's GPS position: the nearest town from GeoNames' list of towns of
//! 5,000 people or more (`data/places.tsv`, CC BY 4.0, shipped inside Apertiph: offline), or, when
//! chosen, OpenStreetMap's Nominatim online (ODbL; answers kept in the library).

use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// A town further away than this isn't the picture's place: it was taken at sea or in the wilderness.
const MAX_TOWN_DISTANCE_KM: f64 = 50.0;

/// A place's name, and its country's code (ISO 3166-1).
#[derive(Clone, Debug, PartialEq)]
pub struct PlaceName {
    pub town: String,
    pub country_code: String,
}

struct Town {
    lat: f64,
    lon: f64,
    name: &'static str,
    country_code: &'static str,
    /// How far from its middle the town goes, estimated from its population. The list has parts of a
    /// big city as towns of their own; within this radius, the place is the city.
    radius_km: f64,
}

/// The towns, by latitude.
static TOWNS: LazyLock<Vec<Town>> = LazyLock::new(|| {
    let mut towns: Vec<Town> = include_str!("../../data/places.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next()?;
            let lat = fields.next()?.parse().ok()?;
            let lon = fields.next()?.parse().ok()?;
            let country_code = fields.next()?;
            let population: f64 = fields.next().and_then(|field| field.parse().ok()).unwrap_or(0.0);
            Some(Town { lat, lon, name, country_code, radius_km: 0.008 * population.sqrt() })
        })
        .collect();
    towns.sort_by(|a, b| a.lat.total_cmp(&b.lat));
    towns
});

/// The distance in km between two positions (haversine).
fn distance_km(from: (f64, f64), to: (f64, f64)) -> f64 {
    let (from_lat, to_lat) = (from.0.to_radians(), to.0.to_radians());
    let lat_difference = to_lat - from_lat;
    let lon_difference = (to.1 - from.1).to_radians();
    let haversine = (lat_difference / 2.0).sin().powi(2)
        + from_lat.cos() * to_lat.cos() * (lon_difference / 2.0).sin().powi(2);
    2.0 * 6371.0 * haversine.sqrt().asin()
}

/// The town at (lat, lon): the biggest one whose radius goes that far, else the nearest within
/// `MAX_TOWN_DISTANCE_KM`.
pub fn nearest_town(lat: f64, lon: f64) -> Option<PlaceName> {
    let towns = &*TOWNS;
    // Only towns within MAX_TOWN_DISTANCE_KM north or south (a degree of latitude is 111 km).
    let lat_span = MAX_TOWN_DISTANCE_KM / 111.0;
    let first_index = towns.partition_point(|town| town.lat < lat - lat_span);
    let nearby_towns: Vec<(f64, &Town)> = towns[first_index..]
        .iter()
        .take_while(|town| town.lat <= lat + lat_span)
        .map(|town| (distance_km((lat, lon), (town.lat, town.lon)), town))
        .filter(|(distance, _)| *distance <= MAX_TOWN_DISTANCE_KM)
        .collect();
    let biggest_town_around = nearby_towns
        .iter()
        .filter(|(distance, town)| *distance <= town.radius_km)
        .max_by(|a, b| a.1.radius_km.total_cmp(&b.1.radius_km));
    biggest_town_around.or_else(|| nearby_towns.iter().min_by(|a, b| a.0.total_cmp(&b.0))).map(|(_, town)| {
        PlaceName { town: town.name.to_string(), country_code: town.country_code.to_string() }
    })
}

/// The place at a position. If `is_online_allowed` (the user's setting, which the caller reads once),
/// Nominatim is asked, at most once a second, as its terms say; its answers are kept in the library.
/// Otherwise, or if that fails, it is the nearest town in the built-in list.
pub fn place_at(
    conn: &rusqlite::Connection,
    lat: f64,
    lon: f64,
    is_online_allowed: bool,
) -> Option<PlaceName> {
    if is_online_allowed {
        if let Some(place) = look_up_online(conn, lat, lon) {
            return Some(place);
        }
    }
    nearest_town(lat, lon)
}

/// Positions are kept to 3 decimals (about 100 m).
fn coordinate_key(degrees: f64) -> i64 {
    (degrees * 1000.0).round() as i64
}

fn look_up_online(conn: &rusqlite::Connection, lat: f64, lon: f64) -> Option<PlaceName> {
    use rusqlite::OptionalExtension;
    let (lat_key, lon_key) = (coordinate_key(lat), coordinate_key(lon));
    let saved_place: Option<PlaceName> = conn
        .query_row(
            "SELECT name, country FROM places WHERE lat = ?1 AND lon = ?2",
            [lat_key, lon_key],
            |row| Ok(PlaceName { town: row.get(0)?, country_code: row.get(1)? }),
        )
        .optional()
        .ok()
        .flatten();
    if saved_place.is_some() {
        return saved_place;
    }
    let found_place = ask_nominatim(lat_key as f64 / 1000.0, lon_key as f64 / 1000.0)?;
    let _ = conn.execute(
        "INSERT OR REPLACE INTO places (lat, lon, name, country) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![lat_key, lon_key, found_place.town, found_place.country_code],
    );
    Some(found_place)
}

/// How long no questions are asked after one that wasn't answered: without a network, each could take 10 seconds.
const PAUSE_WITHOUT_ANSWER: Duration = Duration::from_secs(30);

/// curl's HTTP status when no answer came.
const NO_ANSWER: &str = "000";

/// How long to ask nothing more after an answer with this HTTP status. No answer, or a fault in the server (5xx),
/// may pass. Any other status but 200 is a refusal, such as 429: then nothing more is asked this session.
fn pause_after(http_status: &str) -> Option<Duration> {
    match http_status {
        "200" => None,
        NO_ANSWER => Some(PAUSE_WITHOUT_ANSWER),
        _ if http_status.starts_with('5') => Some(PAUSE_WITHOUT_ANSWER),
        _ => Some(Duration::MAX),
    }
}

/// One question to Nominatim, at least a second after the last. None is asked during a pause (see
/// [`pause_after`]).
fn ask_nominatim(lat: f64, lon: f64) -> Option<PlaceName> {
    struct LastQuestion {
        asked_at: Instant,
        pause: Option<Duration>,
    }
    static LAST_QUESTION: Mutex<Option<LastQuestion>> = Mutex::new(None);
    let mut last_question = crate::fsx::lock_mutex(&LAST_QUESTION);
    if let Some(LastQuestion { asked_at, pause }) = &*last_question {
        if pause.is_some_and(|pause| asked_at.elapsed() < pause) {
            return None;
        }
        let wait = Duration::from_millis(1100).saturating_sub(asked_at.elapsed());
        std::thread::sleep(wait);
    }
    let question = last_question.insert(LastQuestion { asked_at: Instant::now(), pause: None });
    let language = crate::lang::code();
    let url = format!(
        "https://nominatim.openstreetmap.org/reverse?format=jsonv2&zoom=10&lat={lat}&lon={lon}&accept-language={language}"
    );
    let output = std::process::Command::new("curl")
        .args(["-sS", "--max-time", "10", "-w", "\n%{http_code}", "-A"])
        .arg(concat!("Apertiph/", env!("CARGO_PKG_VERSION"), " (picture organiser)"))
        .arg(&url)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, status) = text.rsplit_once('\n')?;
    // (curl has the status 200 also when the rest of the answer didn't come.)
    let http_status = if output.status.success() { status } else { NO_ANSWER };
    question.pause = pause_after(http_status);
    if let Some(pause) = question.pause {
        let length = if pause == Duration::MAX { "this session" } else { "for a while" };
        glib::g_warning!(
            "apertiph",
            "Nominatim didn't answer (status {http_status}): not asked again {length}"
        );
        return None;
    }
    parse_nominatim(body)
}

/// The town (city, town, village…) and country code in Nominatim's answer.
fn parse_nominatim(body: &str) -> Option<PlaceName> {
    let answer: serde_json::Value = serde_json::from_str(body).ok()?;
    let address = answer.get("address")?;
    let name = ["city", "town", "village", "municipality", "hamlet", "suburb", "county"]
        .iter()
        .find_map(|kind| address.get(kind).and_then(|name| name.as_str()))?;
    let country_code =
        address.get("country_code").and_then(|code| code.as_str()).unwrap_or_default().to_uppercase();
    Some(PlaceName { town: name.to_string(), country_code })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place_named(town: &str, country_code: &str) -> Option<PlaceName> {
        Some(PlaceName { town: town.into(), country_code: country_code.into() })
    }

    #[test]
    fn a_moment_without_network_is_only_a_pause() {
        assert_eq!(pause_after("200"), None);
        assert_eq!(pause_after(NO_ANSWER), Some(PAUSE_WITHOUT_ANSWER));
        assert_eq!(pause_after("503"), Some(PAUSE_WITHOUT_ANSWER));
        assert_eq!(pause_after("429"), Some(Duration::MAX), "a refusal is for the whole session");
    }

    #[test]
    fn finds_the_nearest_town() {
        assert_eq!(nearest_town(59.8586, 17.6389), place_named("Uppsala", "SE"));
        assert_eq!(nearest_town(48.8584, 2.2945), place_named("Paris", "FR")); // the Eiffel Tower
        // A small town near a big city is itself.
        assert_eq!(nearest_town(59.6195, 17.7238), place_named("Sigtuna", "SE"));
        // The middle of the Atlantic: no town.
        assert_eq!(nearest_town(30.0, -40.0), None);
    }

    #[test]
    fn reads_nominatim() {
        let body = r#"{"address":{"town":"Sigtuna","municipality":"Sigtuna kommun","country_code":"se"}}"#;
        assert_eq!(parse_nominatim(body), place_named("Sigtuna", "SE"));
        assert_eq!(parse_nominatim(r#"{"error":"Unable to geocode"}"#), None);
    }
}
