// Private Rayman Legends weekly/daily challenge + native OLS/PRUDP server.
// Stores only challenge metadata, player names and scores; never game data.
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DAY_MS: i64 = 86_400_000;
const WEEK_MS: i64 = 7 * DAY_MS;
const MAX_BODY: usize = 32 << 10;
const MAX_REQUEST_BODY: usize = 1 << 20;
const MAX_GHOST_BODY: usize = 1 << 20;
const MAX_UDP_BODY: usize = 64 << 10;
const MAX_RMC: usize = 256 << 10;
const MAX_PLAYERS: usize = 5000;
const MAX_FRIENDS: usize = 256;
const MAX_IDENTITIES: usize = 4096;
const MAX_CONNECTIONS: usize = 128;
const LOG_ROTATE_BYTES: u64 = 4 << 20;
const FREQUENCIES: [&str; 2] = ["daily", "weekly"];
const METRICS: [&str; 3] = ["time", "distance", "lums"];
const LIMITS: [(&str, f64); 5] = [
    ("timeMs", 24.0 * 3600.0 * 1000.0),
    ("distance", 1e7),
    ("lums", 1e6),
    ("deaths", 1e5),
    ("restarts", 1e5),
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct PoolEntry {
    map: String,
    rule: String,
    metric: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

#[derive(Clone, Debug)]
struct Config {
    pool: Vec<PoolEntry>,
    expert_pool: Vec<PoolEntry>,
}

const DEFAULT_POOL: [(&str, &str, &str); 3] = [
    ("goingdown/spikyroad", "challenge_run_main", "distance"),
    ("run/challengerun", "challenge_run_main", "time"),
    ("drc/drc_run", "challenge_run_main", "distance"),
];

fn default_pool() -> Vec<PoolEntry> {
    DEFAULT_POOL
        .iter()
        .map(|(map, rule, metric)| PoolEntry {
            map: map.to_string(),
            rule: rule.to_string(),
            metric: metric.to_string(),
            title: None,
        })
        .collect()
}

fn normalize_config(input: &Value) -> Result<Config, String> {
    let raw_pool = if input.is_array() {
        input.get("pool").cloned().unwrap_or(Value::Null)
    } else if let Some(obj) = input.as_object() {
        obj.get("pool").cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let pool_val = if input.is_array() {
        Some(input.clone())
    } else if raw_pool.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
        Some(raw_pool)
    } else {
        None
    };
    let expert_val = if let Some(obj) = input.as_object() {
        obj.get("expertPool").cloned().filter(|v| v.as_array().map(|a| !a.is_empty()).unwrap_or(false))
    } else {
        None
    };
    let parse = |v: &Value| -> Result<Vec<PoolEntry>, String> {
        let arr = v.as_array().ok_or_else(|| "bad challenge pool entry".to_string())?;
        let mut out = Vec::new();
        for e in arr {
            let obj = e.as_object().ok_or_else(|| "bad challenge pool entry".to_string())?;
            let map = obj.get("map").and_then(|x| x.as_str()).unwrap_or("");
            let rule = obj.get("rule").and_then(|x| x.as_str()).unwrap_or("");
            let metric = obj.get("metric").and_then(|x| x.as_str()).unwrap_or("");
            if map.is_empty() || rule.is_empty() || !METRICS.contains(&metric) {
                return Err("bad challenge pool entry".to_string());
            }
            out.push(PoolEntry {
                map: map.to_string(),
                rule: rule.to_string(),
                metric: metric.to_string(),
                title: obj.get("title").and_then(|x| x.as_str()).map(|s| s.to_string()),
            });
        }
        Ok(out)
    };
    let pool = match pool_val {
        Some(v) => parse(&v)?,
        None => default_pool(),
    };
    let expert_pool = match expert_val {
        Some(v) => parse(&v)?,
        None => pool.clone(),
    };
    Ok(Config { pool, expert_pool })
}

fn mod_i64(n: i64, m: i64) -> i64 {
    ((n % m) + m) % m
}

fn seed_offset(seed: &str, n: usize) -> usize {
    let mut h: u32 = 2166136261;
    for cu in seed.encode_utf16() {
        h = (h ^ (cu as u32)).wrapping_mul(16777619);
    }
    mod_i64(h as i64, n as i64) as usize
}

// ---- UTC date/time helpers (no chrono dependency) -------------------------
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    (y, m as u32, d as u32)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m as i64 - 3 } else { m as i64 + 9 };
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

// JS getUTCDay: Sunday=0 .. Saturday=6 (1970-01-01 is Thursday=4)
fn weekday_sun0(days: i64) -> u32 {
    ((days + 4).rem_euclid(7)) as u32
}

fn iso_week_info(ms: i64) -> (i64, u32, i64) {
    let days = ms.div_euclid(DAY_MS);
    let (_, _, _) = civil_from_days(days);
    let dow = ((weekday_sun0(days) + 6) % 7) as i64; // Monday=0
    let week_start_days = days - dow;
    let thu_days = days + (3 - dow);
    let (week_year, _, _) = civil_from_days(thu_days);
    let jan1 = days_from_civil(week_year, 1, 1);
    let week = 1 + (thu_days - jan1).div_euclid(7) as u32;
    (week_year, week, week_start_days * DAY_MS)
}

fn period_key_for(ms: i64, frequency: &str) -> String {
    let days = ms.div_euclid(DAY_MS);
    if frequency == "daily" {
        let (y, m, d) = civil_from_days(days);
        return format!("{:04}-{:02}-{:02}", y, m, d);
    }
    let (y, w, _) = iso_week_info(ms);
    format!("{:04}-W{:02}", y, w)
}

struct Period {
    start_at: i64,
    end_at: i64,
    serial: i64,
}

fn parse_period(key: &str, frequency: &str) -> Option<Period> {
    if frequency == "daily" {
        let b = key.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let y: i64 = key[0..4].parse().ok()?;
        let m: u32 = key[5..7].parse().ok()?;
        let d: u32 = key[8..10].parse().ok()?;
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        let start_days = days_from_civil(y, m, d);
        let (cy, cm, cd) = civil_from_days(start_days);
        if cy != y || cm != m || cd != d {
            return None;
        }
        let start_at = start_days * DAY_MS;
        return Some(Period { start_at, end_at: start_at + DAY_MS, serial: start_at.div_euclid(DAY_MS) });
    }
    let b = key.as_bytes();
    if b.len() != 8 || &key[4..6] != "-W" {
        return None;
    }
    let year: i64 = key[0..4].parse().ok()?;
    let week: u32 = key[6..8].parse().ok()?;
    if !(1..=53).contains(&week) {
        return None;
    }
    let jan4 = days_from_civil(year, 1, 4);
    let dow = ((weekday_sun0(jan4) + 6) % 7) as i64;
    let start_days = jan4 - dow + (week as i64 - 1) * 7;
    let start_at = start_days * DAY_MS;
    let (iy, iw, _) = iso_week_info(start_at);
    if format!("{:04}-W{:02}", iy, iw) != key {
        return None;
    }
    Some(Period { start_at, end_at: start_at + WEEK_MS, serial: start_at.div_euclid(WEEK_MS) })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Challenge {
    id: String,
    period: String,
    frequency: String,
    expert: bool,
    map: String,
    rule: String,
    metric: String,
    title: String,
    start_at: i64,
    end_at: i64,
}

fn build_challenge(id: &str, cfg: &Config, seed: &str) -> Option<Challenge> {
    let mut found: Option<(&str, &str)> = None;
    for frequency in FREQUENCIES {
        for expert in [false, true] {
            let suffix = format!("-{}-{}", frequency, if expert { "expert" } else { "normal" });
            if id.ends_with(&suffix) {
                found = Some((frequency, if expert { "expert" } else { "normal" }));
                break;
            }
        }
    }
    let (frequency, level) = found?;
    let suffix_len = 1 + frequency.len() + 1 + level.len();
    if id.len() <= suffix_len {
        return None;
    }
    let key = &id[..id.len() - suffix_len];
    let p = parse_period(key, frequency)?;
    let expert = level == "expert";
    let list = if expert { &cfg.expert_pool } else { &cfg.pool };
    let offset = seed_offset(seed, list.len());
    let index = mod_i64(p.serial + offset as i64 + if expert { 1 } else { 0 }, list.len() as i64) as usize;
    let pick = &list[index];
    let frequency_title = if frequency == "daily" { "Daily" } else { "Weekly" };
    let title = pick.title.clone().unwrap_or_else(|| {
        format!("{} Challenge{}", frequency_title, if expert { " (Expert)" } else { "" })
    });
    Some(Challenge {
        id: id.to_string(),
        period: key.to_string(),
        frequency: frequency.to_string(),
        expert,
        map: pick.map.clone(),
        rule: pick.rule.clone(),
        metric: pick.metric.clone(),
        title,
        start_at: p.start_at,
        end_at: p.end_at,
    })
}


fn active_challenges(now: i64, cfg: &Config, seed: &str) -> Vec<Challenge> {
    let mut out = Vec::new();
    for frequency in FREQUENCIES {
        let key = period_key_for(now, frequency);
        for expert in [false, true] {
            let id = format!("{}-{}-{}", key, frequency, if expert { "expert" } else { "normal" });
            if let Some(c) = build_challenge(&id, cfg, seed) {
                out.push(c);
            }
        }
    }
    out
}

fn ols_mode_for_challenge(c: &Challenge) -> u32 {
    if c.frequency == "weekly" {
        if c.expert { 3 } else { 1 }
    } else if c.expert {
        2
    } else {
        0
    }
}

fn ols_level_id_for_challenge(c: &Challenge) -> u32 {
    let ids = match (c.map.as_str(), c.metric.as_str()) {
        ("run/challengerun", "distance") => (22, 23, 0, 1),
        ("run/challengerun", "lums") => (24, 25, 2, 3),
        ("run/challengerun", "time") => (26, 27, 4, 5),
        ("goingdown/spikyroad", "distance") => (28, 29, 6, 7),
        ("goingdown/spikyroad", "lums") => (30, 31, 8, 9),
        ("goingdown/spikyroad", "time") => (32, 33, 10, 11),
        ("goingup", "time") => (35, 35, 13, 13),
        ("goingup", _) => (34, 34, 12, 12),
        ("drc/drc_run", "lums") => (38, 38, 16, 16),
        ("drc/drc_run", _) => (36, 37, 14, 15),
        ("shaolinplaza", "time") => (42, 43, 20, 21),
        ("shaolinplaza", _) => (40, 41, 18, 19),
        (_, "distance") => (22, 23, 0, 1),
        (_, "lums") => (24, 25, 2, 3),
        _ => (26, 27, 4, 5),
    };
    let key = format!("{}{}", if c.frequency == "weekly" { "w" } else { "d" }, if c.expert { "e" } else { "n" });
    match key.as_str() {
        "wn" => ids.0,
        "we" => ids.1,
        "dn" => ids.2,
        _ => ids.3,
    }
}
fn ols_world_mode(level_id: u32) -> (u32, u32) {
    const RUN: u32 = 0x7c857d5d;
    const SPIKYROAD: u32 = 0x66d13e77;
    const GOINGUP: u32 = 0x1ce567c2;
    const CASTLE: u32 = 0x51336c3a;
    const SHAOLIN: u32 = 0xfeb74f1a;
    match level_id {
        0 | 1 | 22 | 23 => (RUN, 0),
        2 | 3 | 24 | 25 => (RUN, 1),
        4 | 5 | 26 | 27 => (RUN, 2),
        6 | 7 | 28 | 29 => (SPIKYROAD, 0),
        8 | 9 | 30 | 31 => (SPIKYROAD, 1),
        10 | 11 | 32 | 33 => (SPIKYROAD, 2),
        12 | 34 => (GOINGUP, 0),
        13 | 35 => (GOINGUP, 2),
        14 | 15 | 36 | 37 => (CASTLE, 0),
        16 | 38 => (CASTLE, 1),
        17 | 39 => (SHAOLIN, 4),
        18 | 19 | 40 | 41 => (SHAOLIN, 1),
        20 | 21 | 42 | 43 => (SHAOLIN, 5),
        _ => (RUN, 0),
    }
}

fn ols_level_config(level_id: u32) -> (f32, f32) {
    let fa: [f32; 44] = [
        -1.0, -1.0, 150.0, 200.0, 250.0, 300.0, -1.0, -1.0, 150.0, 200.0, 250.0, 300.0,
        -1.0, 250.0, -1.0, -1.0, 150.0, -1.0, 200.0, 250.0, 60.0, 60.0,
        -1.0, -1.0, 200.0, 250.0, 300.0, 350.0, -1.0, -1.0, 200.0, 250.0, 300.0, 350.0,
        -1.0, 300.0, -1.0, -1.0, 200.0, -1.0, 250.0, 300.0, 60.0, 60.0,
    ];
    let fb: [f32; 44] = [
        30.0, 30.0, 180.0, 180.0, 180.0, 180.0, 30.0, 30.0, 180.0, 180.0, 180.0, 180.0,
        30.0, 180.0, 30.0, 20.0, 180.0, 5.0, 180.0, 180.0, 5.0, 5.0,
        30.0, 30.0, 180.0, 180.0, 180.0, 180.0, 30.0, 30.0, 180.0, 180.0, 180.0, 180.0,
        30.0, 180.0, 30.0, 30.0, 180.0, 5.0, 180.0, 180.0, 5.0, 5.0,
    ];
    let i = (level_id as usize).min(43);
    (fa[i], fb[i])
}

fn ols_challenge_numeric_id(c: &Challenge) -> u32 {
    let mut h: u32 = 2166136261;
    for cu in c.id.encode_utf16() {
        h = (h ^ (cu as u32)).wrapping_mul(16777619);
    }
    h
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Entry {
    player_id: String,
    name: String,
    time_ms: i64,
    distance: i64,
    lums: i64,
    deaths: i64,
    restarts: i64,
    completed: bool,
    submitted_at: i64,
    attempts: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct OlsAttribute {
    #[serde(default)]
    attribute_type: i8,
    #[serde(default)]
    attribute_value: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct OlsMessage {
    #[serde(default)]
    message_type: i8,
    #[serde(default)]
    prompt: bool,
    #[serde(default)]
    drc: bool,
    #[serde(default)]
    bloomberg: bool,
    #[serde(default)]
    date: i64,
    #[serde(default)]
    duration: u32,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    buttons: Vec<String>,
    #[serde(default)]
    attributes: Vec<OlsAttribute>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq)]
struct OlsLevel {
    #[serde(default)]
    level_id: u32,
    #[serde(default)]
    lums_count: u32,
    #[serde(default)]
    teensies_mask: u32,
    #[serde(default)]
    best_time: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct SavedGhost {
    #[serde(default)]
    id_competition: u32,
    #[serde(default)]
    id_costume: u32,
    #[serde(default)]
    score: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct Override {
    map: String,
    rule: String,
    metric: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct PlayerStats {
    #[serde(default)]
    level: i32,
    #[serde(default)]
    currency: i64,
    #[serde(default)]
    costume: u32,
    #[serde(default)]
    bronze: u32,
    #[serde(default)]
    silver: u32,
    #[serde(default)]
    gold: u32,
    #[serde(default)]
    diamond: u32,
    #[serde(default)]
    run_distance: i64,
    #[serde(default)]
    kills: i64,
    #[serde(default)]
    jumps: i64,
    #[serde(default)]
    deaths: i64,
}

impl PlayerStats {
    fn cups(&self) -> i64 {
        self.diamond as i64 * 50 + self.gold as i64 * 10 + self.silver as i64 * 5 + self.bronze as i64
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Player {
    pid: u32,
    #[serde(rename = "ubiId")]
    ubi_id: String,
    name: String,
    #[serde(default)]
    country: String,
    #[serde(default)]
    friends: Vec<String>,
    #[serde(default)]
    friend_requests: Vec<String>,
    #[serde(default)]
    stats: PlayerStats,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Persisted {
    version: u32,
    challenges: HashMap<String, Challenge>,
    scores: HashMap<String, HashMap<String, Entry>>,
    overrides: HashMap<String, Override>,
    #[serde(default)]
    players: HashMap<String, Player>,
    #[serde(default)]
    messages: HashMap<u32, Vec<OlsMessage>>,
    #[serde(default)]
    levels: HashMap<String, Vec<OlsLevel>>,
    #[serde(default)]
    invasion_scores: HashMap<String, f32>,
    #[serde(default)]
    ghosts_saved: HashMap<u64, SavedGhost>,
    #[serde(default = "default_next_pid")]
    next_pid: u32,
}

fn default_next_pid() -> u32 {
    1000
}

impl Default for Persisted {
    fn default() -> Self {
        Persisted {
            version: 2,
            challenges: HashMap::new(),
            scores: HashMap::new(),
            overrides: HashMap::new(),
            players: HashMap::new(),
            messages: HashMap::new(),
            levels: HashMap::new(),
            invasion_scores: HashMap::new(),
            ghosts_saved: HashMap::new(),
            next_pid: 1000,
        }
    }
}

impl Override {
    fn apply(&self, base: &Challenge) -> Challenge {
        let mut out = base.clone();
        out.map = self.map.clone();
        out.rule = self.rule.clone();
        out.metric = self.metric.clone();
        if let Some(t) = &self.title {
            out.title = t.clone();
        }
        out
    }
}

struct AppState {
    cfg: Config,
    seed: String,
    admin_token: Option<String>,
    data_dir: PathBuf,
    data_file: PathBuf,
    state: Persisted,
    conn_sig: u32,
    sessions: HashMap<u8, Session>,
    pending_syn: HashMap<u8, u32>,
    identity_by_ip: HashMap<String, String>,
    last_save_id: u32,
    rate_buckets: HashMap<String, (i64, f64)>,
    public_host: String,
    udp_port: u16,
}

#[derive(Clone, Debug)]
struct Session {
    #[allow(dead_code)]
    server_sig: u32,
    client_sig: u32,
    #[allow(dead_code)]
    client_session: u8,
    server_session: u8,
    server_seq: u16,
    #[allow(dead_code)]
    sequence: u16,
    identity: Option<String>,
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn metric_value(e: &Entry, metric: &str) -> i64 {
    match metric {
        "time" => e.time_ms,
        "distance" => e.distance,
        "lums" => e.lums,
        _ => 0,
    }
}

fn better(challenge: &Challenge, entry: &Entry, prev: Option<&Entry>) -> bool {
    let prev = match prev {
        Some(p) => p,
        None => return true,
    };
    if challenge.metric == "time" {
        let ac = entry.completed && entry.time_ms > 0;
        let bc = prev.completed && prev.time_ms > 0;
        if ac != bc {
            return ac;
        }
        return if ac { entry.time_ms < prev.time_ms } else { entry.submitted_at < prev.submitted_at };
    }
    metric_value(entry, &challenge.metric) > metric_value(prev, &challenge.metric)
}

fn rank_entries(challenge: &Challenge, map: Option<&HashMap<String, Entry>>) -> Vec<(usize, Entry)> {
    let mut entries: Vec<Entry> = map.map(|m| m.values().cloned().collect()).unwrap_or_default();
    entries.sort_by(|a, b| {
        if challenge.metric == "time" {
            let ac = a.completed && a.time_ms > 0;
            let bc = b.completed && b.time_ms > 0;
            if ac != bc {
                return if ac { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
            }
            if ac {
                let diff = a.time_ms - b.time_ms;
                if diff != 0 {
                    return if diff < 0 { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
                }
            }
        } else {
            let av = metric_value(a, &challenge.metric);
            let bv = metric_value(b, &challenge.metric);
            let diff = bv - av;
            if diff != 0 {
                return if diff < 0 { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater };
            }
        }
        a.submitted_at.cmp(&b.submitted_at)
    });
    entries.into_iter().enumerate().map(|(i, e)| (i + 1, e)).collect()
}

impl AppState {
    fn load(cfg: Config, seed: String, admin_token: Option<String>, data_dir: PathBuf) -> std::io::Result<Self> {
        fs::create_dir_all(&data_dir)?;
        let data_file = data_dir.join("leaderboards.json");
        let mut state = Persisted::default();
        match fs::read_to_string(&data_file) {
            Ok(raw) => match serde_json::from_str::<Value>(&raw) {
                Ok(v) if v.get("challenges").map(|x| x.is_object()).unwrap_or(false) && v.get("scores").map(|x| x.is_object()).unwrap_or(false) => {
                    let mut loaded: Persisted = serde_json::from_value(v).unwrap_or_default();
                    if loaded.next_pid < 1000 {
                        loaded.next_pid = loaded.players.values().map(|p| p.pid + 1).max().unwrap_or(1000);
                    }
                    state = Persisted {
                        version: 2,
                        challenges: loaded.challenges,
                        scores: loaded.scores,
                        overrides: loaded.overrides,
                        players: loaded.players,
                        messages: loaded.messages,
                        levels: loaded.levels,
                        invasion_scores: loaded.invasion_scores,
                        ghosts_saved: loaded.ghosts_saved,
                        next_pid: loaded.next_pid,
                    };
                }
                _ => {
                    let corrupt = data_dir.join(format!("leaderboards.json.corrupt-{}", now_ms()));
                    let _ = fs::rename(&data_file, corrupt);
                }
            },
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    let corrupt = data_dir.join(format!("leaderboards.json.corrupt-{}", now_ms()));
                    let _ = fs::rename(&data_file, corrupt);
                }
            }
        }
        let mut app = AppState {
            cfg,
            seed,
            admin_token,
            data_dir,
            data_file,
            state,
            conn_sig: 0x12345678,
            sessions: HashMap::new(),
            pending_syn: HashMap::new(),
            identity_by_ip: HashMap::new(),
            last_save_id: 0,
            rate_buckets: HashMap::new(),
            public_host: "127.0.0.1".to_string(),
            udp_port: 21030,
        };
        app.remember_active(now_ms());
        app.save();
        Ok(app)
    }

    fn player_for(&mut self, identity: &str) -> Player {
        if let Some(p) = self.state.players.get(identity) {
            return p.clone();
        }
        if self.state.players.len() >= MAX_PLAYERS {
            return Player {
                pid: PRUDP_PID,
                ubi_id: format!("player-{}", PRUDP_PID),
                name: "Player".to_string(),
                country: "PL".to_string(),
                friends: Vec::new(),
                friend_requests: Vec::new(),
                stats: PlayerStats::default(),
            };
        }
        let pid = self.state.next_pid.max(1000);
        self.state.next_pid = pid + 1;
        let p = Player {
            pid,
            ubi_id: format!("player-{}", pid),
            name: "Player".to_string(),
            country: "PL".to_string(),
            friends: Vec::new(),
            friend_requests: Vec::new(),
            stats: PlayerStats::default(),
        };
        self.state.players.insert(identity.to_string(), p.clone());
        self.save();
        p
    }

    fn player_by_pid(&self, pid: u32) -> Option<&Player> {
        self.state.players.values().find(|p| p.pid == pid)
    }

    fn friend_names_for(&self, player: &Player) -> Vec<String> {
        player
            .friends
            .iter()
            .map(|fid| self.state.players.get(fid).map(|p| p.name.clone()).unwrap_or_else(|| fid.clone()))
            .collect()
    }

    fn friend_requests_json(&self, player: &Player) -> Vec<Value> {
        player
            .friend_requests
            .iter()
            .map(|id| {
                let name = self.state.players.get(id).map(|p| p.name.clone()).unwrap_or_else(|| id.clone());
                json!({"playerId": id, "name": name})
            })
            .collect()
    }

    fn friend_request_names_for(&self, player: &Player) -> Vec<String> {
        player
            .friend_requests
            .iter()
            .map(|fid| self.state.players.get(fid).map(|p| p.name.clone()).unwrap_or_else(|| fid.clone()))
            .collect()
    }

    fn resolve_player_target(&self, friend_id: &str, friend_name: &str) -> Option<String> {
        let fid = friend_id.trim();
        if !fid.is_empty() && self.state.players.contains_key(fid) {
            return Some(fid.to_string());
        }
        let name = if !friend_name.trim().is_empty() { friend_name.trim() } else { fid };
        if name.is_empty() {
            return None;
        }
        self.state
            .players
            .iter()
            .filter(|(_, p)| p.name == name)
            .max_by_key(|(_, p)| p.pid)
            .map(|(id, _)| id.clone())
    }

    fn add_friend_mutual(&mut self, a: &str, b: &str) {
        if let Some(pa) = self.state.players.get_mut(a) {
            if pa.friends.len() < MAX_FRIENDS && !pa.friends.iter().any(|f| f == b) {
                pa.friends.push(b.to_string());
            }
        }
        if let Some(pb) = self.state.players.get_mut(b) {
            if pb.friends.len() < MAX_FRIENDS && !pb.friends.iter().any(|f| f == a) {
                pb.friends.push(a.to_string());
            }
        }
    }

    fn request_friend(&mut self, from: &str, to: &str) -> &'static str {
        if let Some(p) = self.state.players.get(from) {
            if p.friends.iter().any(|f| f == to) {
                return "already_friends";
            }
        }
        let reciprocal = self
            .state
            .players
            .get(from)
            .map(|p| p.friend_requests.iter().any(|f| f == to))
            .unwrap_or(false);
        if reciprocal {
            if let Some(p) = self.state.players.get_mut(from) {
                p.friend_requests.retain(|f| f != to);
            }
            if let Some(p) = self.state.players.get_mut(to) {
                p.friend_requests.retain(|f| f != from);
            }
            self.add_friend_mutual(from, to);
            return "accepted";
        }
        let already = self
            .state
            .players
            .get(to)
            .map(|p| p.friend_requests.iter().any(|f| f == from))
            .unwrap_or(false);
        if !already {
            if let Some(p) = self.state.players.get_mut(to) {
                if p.friend_requests.len() < MAX_FRIENDS {
                    p.friend_requests.push(from.to_string());
                }
            }
        }
        "request_sent"
    }

    fn rich_profile_bytes(&self, pid: u32, now: i64) -> Vec<u8> {
        let (identity, player) = match self.state.players.iter().find(|(_, p)| p.pid == pid) {
            Some((k, p)) => (Some(k.clone()), p.clone()),
            None => (
                None,
                Player {
                    pid,
                    ubi_id: format!("player-{}", pid),
                    name: "Player".to_string(),
                    country: "PL".to_string(),
                    friends: Vec::new(),
                    friend_requests: Vec::new(),
                    stats: PlayerStats::default(),
                },
            ),
        };
        let st = &player.stats;
        let active = self.ols_active_by_mode(now);
        let total_players = self.state.players.len().max(1) as u32;
        let rank_of = |f: fn(&PlayerStats) -> i64, value: i64| -> u32 {
            1 + self.state.players.values().filter(|p| p.pid != pid && f(&p.stats) > value).count() as u32
        };
        let played: u16 = identity
            .as_ref()
            .map(|id| self.state.scores.values().filter(|m| m.contains_key(id)).count().min(u16::MAX as usize) as u16)
            .unwrap_or(0);
        let mode_played = |mode: usize| -> u8 {
            let (Some(id), Some(Some(c))) = (identity.as_ref(), active.get(mode)) else { return 0 };
            self.state.scores.get(&c.id).map(|m| m.contains_key(id)).unwrap_or(false) as u8
        };
        let mode_stat = |mode: usize| -> (f32, u32, u8) {
            let Some(Some(c)) = active.get(mode) else { return (0.0, 0, 0) };
            let unit = if c.metric == "time" { 0u8 } else { 1u8 };
            let Some(id) = identity.as_ref() else { return (0.0, 0, unit) };
            let ranked = rank_entries(c, self.ranked_map(&c.id).as_ref());
            match ranked.iter().find(|(_, e)| &e.player_id == id) {
                Some((rank, e)) => (entry_score(c, e), *rank as u32, unit),
                None => (0.0, 0, unit),
            }
        };
        let meals_rank = rank_of(|s| s.cups(), st.cups());
        let (d_stat, d_rank, d_unit) = mode_stat(0);
        let (w_stat, w_rank, w_unit) = mode_stat(1);
        let (de_stat, de_rank, de_unit) = mode_stat(2);
        let (we_stat, we_rank, we_unit) = mode_stat(3);
        let u16c = |v: u32| v.min(u16::MAX as u32) as u16;
        let w = RmcWriter::new()
            .u32(pid)
            .str(&player.name)
            .u16(if player.country.is_empty() { country_id("PL") } else { country_id(&player.country) })
            .u32(0)
            .u32(st.costume)
            .u16(played)
            .u8(mode_played(0))
            .u8(mode_played(1))
            .u8(mode_played(2))
            .u8(mode_played(3))
            .u16(u16c(st.diamond))
            .u16(u16c(st.gold))
            .u16(u16c(st.silver))
            .u16(u16c(st.bronze))
            .u32(meals_rank)
            .u32(total_players)
            .f32(st.run_distance as f32)
            .u32(rank_of(|s| s.run_distance, st.run_distance))
            .f32(st.currency as f32)
            .u32(rank_of(|s| s.currency, st.currency))
            .f32(st.deaths as f32)
            .u32(rank_of(|s| s.deaths, st.deaths))
            .f32(st.jumps as f32)
            .u32(rank_of(|s| s.jumps, st.jumps))
            .f32(st.kills as f32)
            .u32(rank_of(|s| s.kills, st.kills))
            .f32(d_stat)
            .u32(d_rank)
            .u8(d_unit)
            .f32(w_stat)
            .u32(w_rank)
            .u8(w_unit)
            .f32(de_stat)
            .u32(de_rank)
            .u8(de_unit)
            .f32(we_stat)
            .u32(we_rank)
            .u8(we_unit);
        w.out()
    }

    fn stats_leaderboard_body(&self, kind: &str, unit: u32) -> Vec<u8> {
        let value_of: fn(&PlayerStats) -> i64 = match kind {
            "cups" => |s| s.cups(),
            "distance" => |s| s.run_distance,
            "lums" => |s| s.currency,
            "fails" => |s| s.deaths,
            "jumps" => |s| s.jumps,
            _ => |s| s.kills,
        };
        let mut players: Vec<&Player> = self.state.players.values().collect();
        players.sort_by(|a, b| value_of(&b.stats).cmp(&value_of(&a.stats)).then_with(|| a.pid.cmp(&b.pid)));
        let total = players.len();
        let mut w = RmcWriter::new().u32(total as u32);
        for (i, p) in players.iter().enumerate() {
            let value = value_of(&p.stats) as f32;
            let country = if p.country.is_empty() { country_id("PL") } else { country_id(&p.country) } as u32;
            w = w
                .u32(p.pid)
                .str(&p.name)
                .f32(value)
                .u32((i + 1) as u32)
                .u32(p.stats.costume)
                .u32(0)
                .u32(country);
        }
        w.u32(0).u32(0).u32(unit).u32(total as u32).u8(1).out()
    }

    /// Renames a player and refreshes cached leaderboard rows for that identity.
    fn set_country(&mut self, identity: &str, raw: &str) -> bool {
        let Some(country) = clean_country(raw) else { return false };
        let Some(p) = self.state.players.get_mut(identity) else { return false };
        if p.country == country {
            return false;
        }
        p.country = country;
        self.save();
        true
    }

    fn rename_player(&mut self, identity: &str, raw_name: &str) -> bool {
        let Some(name) = clean_display_name(raw_name) else { return false };
        let mut changed = false;
        if let Some(p) = self.state.players.get_mut(identity) {
            if p.name != name {
                p.name = name.clone();
                changed = true;
            }
        }
        for board in self.state.scores.values_mut() {
            if let Some(entry) = board.get_mut(identity) {
                if entry.name != name {
                    entry.name = name.clone();
                    changed = true;
                }
            }
        }
        if changed {
            self.save();
        }
        changed
    }

    fn set_public(&mut self, host: String, udp_port: u16) {
        self.public_host = host;
        self.udp_port = udp_port;
    }

    fn remember_identity(&mut self, client_key: &str, identity: &str) {
        if !self.identity_by_ip.contains_key(client_key) && self.identity_by_ip.len() >= MAX_IDENTITIES {
            self.identity_by_ip.clear();
        }
        self.identity_by_ip.insert(client_key.to_string(), identity.to_string());
    }

    fn allow_rate(&mut self, key: &str, now: i64, per_sec: f64, burst: f64) -> bool {
        if !self.rate_buckets.contains_key(key) && self.rate_buckets.len() >= MAX_IDENTITIES {
            self.rate_buckets.clear();
        }
        let e = self.rate_buckets.entry(key.to_string()).or_insert((now, burst));
        let elapsed = ((now - e.0).max(0) as f64) / 1000.0;
        e.1 = (e.1 + elapsed * per_sec).min(burst);
        e.0 = now;
        if e.1 >= 1.0 {
            e.1 -= 1.0;
            true
        } else {
            false
        }
    }

    fn identity_for(&mut self, session: &mut Session, client_key: &str, hint: Option<&str>) -> String {
        if let Some(h) = hint.filter(|s| !s.trim().is_empty()) {
            session.identity = Some(h.to_string());
            self.remember_identity(client_key, h);
            return h.to_string();
        }
        if let Some(id) = &session.identity {
            return id.clone();
        }
        if let Some(id) = self.identity_by_ip.get(client_key).cloned() {
            session.identity = Some(id.clone());
            return id;
        }
        let id = format!("anon-{}", PRUDP_PID);
        session.identity = Some(id.clone());
        id
    }

    fn save(&self) {
        let body = match serde_json::to_string(&self.state) {
            Ok(b) => b,
            Err(_) => return,
        };
        let tmp = self.data_dir.join(format!("leaderboards.json.{}.{}.tmp", std::process::id(), now_ms()));
        if fs::write(&tmp, body).is_ok() {
            let _ = fs::rename(&tmp, &self.data_file);
        }
    }

    fn resolve_challenge(&self, id: &str) -> Option<Challenge> {
        if id.is_empty() {
            return None;
        }
        if let Some(c) = self.state.challenges.get(id) {
            return Some(c.clone());
        }
        let base = build_challenge(id, &self.cfg, &self.seed)?;
        Some(match self.state.overrides.get(id) {
            Some(o) => o.apply(&base),
            None => base,
        })
    }

    fn remember_active(&mut self, now: i64) -> bool {
        let mut changed = false;
        for base in active_challenges(now, &self.cfg, &self.seed) {
            let challenge = match self.state.overrides.get(&base.id) {
                Some(o) => o.apply(&base),
                None => base,
            };
            if self.state.challenges.get(&challenge.id) != Some(&challenge) {
                self.state.challenges.insert(challenge.id.clone(), challenge);
                changed = true;
            }
        }
        changed
    }

    fn ranked_map(&self, challenge_id: &str) -> Option<HashMap<String, Entry>> {
        Some(self.state.scores.get(challenge_id).cloned().unwrap_or_default())
    }

    /// Drop the old temporary demo players and their seeded scores, so only
    /// real players remain and each challenge board is wiped with its period.
    fn purge_demo_players(&mut self) {
        const DEMOS: [&str; 6] = ["demo-seed-1", "demo-seed-2", "demo-seed-3", "demo-seed-4", "demo-seed-5", "demo-seed-6"];
        let mut changed = false;
        for d in DEMOS {
            if self.state.players.remove(d).is_some() {
                changed = true;
            }
        }
        for scores in self.state.scores.values_mut() {
            for d in DEMOS {
                if scores.remove(d).is_some() {
                    changed = true;
                }
            }
        }
        let before = self.state.scores.len();
        self.state.scores.retain(|_, scores| !scores.is_empty());
        if self.state.scores.len() != before {
            changed = true;
        }
        if changed {
            self.save();
        }
    }

    fn leaderboard_entry_value(&self, entry: &Entry, rank: usize) -> Value {
        let mut obj = match serde_json::to_value(entry).unwrap_or(Value::Null) {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        obj.insert("rank".to_string(), json!(rank));
        if let Some(p) = self.state.players.get(&entry.player_id) {
            obj.insert("country".to_string(), json!(p.country));
        }
        Value::Object(obj)
    }

    fn leaderboard_value(&self, challenge_id: &str, limit: usize, offset: usize, player_id: Option<&str>) -> Option<Value> {
        self.leaderboard_value_scoped(challenge_id, limit, offset, player_id, "global", None)
    }

    fn leaderboard_value_scoped(
        &self,
        challenge_id: &str,
        limit: usize,
        offset: usize,
        player_id: Option<&str>,
        scope: &str,
        country: Option<&str>,
    ) -> Option<Value> {
        let challenge = self.resolve_challenge(challenge_id)?;
        let mut map = self.ranked_map(challenge_id).unwrap_or_default();
        match scope {
            "friends" => {
                if let Some(pid) = player_id {
                    let mut allowed = vec![pid.to_string()];
                    if let Some(p) = self.state.players.get(pid) {
                        allowed.extend(p.friends.iter().cloned());
                    }
                    map.retain(|k, _| allowed.iter().any(|a| a == k));
                }
            }
            "country" => {
                let cc = country.unwrap_or("").to_ascii_uppercase();
                map.retain(|k, _| self.state.players.get(k).map(|p| p.country == cc).unwrap_or(false));
            }
            _ => {}
        }
        let ranked = rank_entries(&challenge, Some(&map));
        let total = ranked.len();
        let valid_offset = offset.min(total);
        let entries: Vec<Value> = ranked
            .iter()
            .skip(valid_offset)
            .take(limit)
            .map(|(rank, e)| self.leaderboard_entry_value(e, *rank))
            .collect();
        let me = player_id.and_then(|pid| {
            ranked.iter().find(|(_, e)| e.player_id == pid)
                .map(|(rank, e)| self.leaderboard_entry_value(e, *rank))
        });
        Some(json!({
            "challengeId": challenge_id,
            "challenge": serde_json::to_value(&challenge).unwrap_or(Value::Null),
            "total": total,
            "offset": valid_offset,
            "entries": entries,
            "me": me,
        }))
    }

    fn archive_list(&self, now: i64, frequency: Option<&str>, count: Option<i64>) -> Vec<Value> {
        let mut out = Vec::new();
        let mut add = |freq: &str| {
            if !FREQUENCIES.contains(&freq) {
                return;
            }
            let max = if freq == "weekly" { 52 } else { 31 };
            let want = match count {
                Some(n) => n.min(max).max(0) as i64,
                None => if freq == "weekly" { 4 } else { 7 },
            };
            for i in 0..want {
                let t = now - i * if freq == "weekly" { WEEK_MS } else { DAY_MS };
                let key = period_key_for(t, freq);
                for expert in [false, true] {
                    let id = format!("{}-{}-{}", key, freq, if expert { "expert" } else { "normal" });
                    let challenge = match self.resolve_challenge(&id) {
                        Some(c) => c,
                        None => continue,
                    };
                    let ranked = rank_entries(&challenge, self.ranked_map(&id).as_ref());
                    let top: Vec<Value> = ranked
                        .iter()
                        .take(3)
                        .map(|(rank, e)| {
                            let mut obj = Map::new();
                            obj.insert("rank".to_string(), json!(rank));
                            obj.insert("playerId".to_string(), json!(e.player_id));
                            obj.insert("name".to_string(), json!(e.name));
                            obj.insert(challenge.metric.clone(), json!(metric_value(e, &challenge.metric)));
                            Value::Object(obj)
                        })
                        .collect();
                    let mut base = match serde_json::to_value(&challenge).unwrap_or(Value::Null) {
                        Value::Object(m) => m,
                        _ => Map::new(),
                    };
                    base.insert("active".to_string(), json!(now >= challenge.start_at && now < challenge.end_at));
                    base.insert("total".to_string(), json!(ranked.len()));
                    base.insert("top".to_string(), Value::Array(top));
                    out.push(Value::Object(base));
                }
            }
        };
        if let Some(f) = frequency {
            add(f);
        } else {
            add("weekly");
            add("daily");
        }
        out
    }

    fn admin_allowed(&self, headers: &HashMap<String, String>) -> bool {
        let token = match &self.admin_token {
            Some(t) => t,
            None => return false,
        };
        let Some(given) = headers.get("x-admin-token") else { return false };
        let (a, b) = (given.as_bytes(), token.as_bytes());
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for i in 0..a.len() {
            diff |= a[i] ^ b[i];
        }
        diff == 0
    }

    fn parse_json_body(body: &[u8]) -> Result<Value, (u16, Value)> {
        serde_json::from_slice::<Value>(body).map_err(|_| (400, json!({"error": "bad JSON"})))
    }

    fn api(&mut self, method: &str, path: &str, query: &HashMap<String, String>, headers: &HashMap<String, String>, body: &[u8]) -> (u16, Value) {
        if path == "/api/countries" && method == "GET" {
            return (200, json!({"countries": COUNTRY_CODES.to_vec()}));
        }
        if path == "/api/health" && method == "GET" {
            return (200, json!({"ok": true, "service": "rayman-legends-online", "time": now_ms(), "pool": self.cfg.pool.len()}));
        }
        if path == "/api/claim" && method == "POST" {
            let body = match Self::parse_json_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let obj = match body.as_object() {
                Some(o) => o,
                None => return (400, json!({"error": "bad body"})),
            };
            let claimed = obj.get("playerId").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if !valid_player_id(&claimed) {
                return (400, json!({"error": "bad playerId"}));
            }
            let player_id = match api_actor(headers, &claimed) {
                Ok(id) => id,
                Err(e) => return e,
            };
            let fresh = obj.get("fresh") == Some(&Value::Bool(true));
            if let Some(existing) = self.state.players.get(&player_id).cloned() {
                if fresh {
                    return (409, json!({"error": "playerId already allocated"}));
                }
                if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
                    self.rename_player(&player_id, name);
                }
                let set_country = obj.get("setCountry") == Some(&Value::Bool(true));
                if set_country || existing.country.is_empty() {
                    if let Some(country) = obj.get("country").and_then(|v| v.as_str()) {
                        self.set_country(&player_id, country);
                    }
                }
                let player = self.state.players.get(&player_id).cloned().unwrap_or(existing);
                let country = if player.country.is_empty() { "PL".to_string() } else { player.country.clone() };
                return (200, json!({
                    "playerId": player_id,
                    "pid": player.pid,
                    "ubiId": player.ubi_id,
                    "name": player.name,
                    "country": country,
                    "countryId": country_id(&country),
                    "friends": player.friends,
                    "friendNames": self.friend_names_for(&player),
                    "requests": self.friend_requests_json(&player),
                    "requestNames": self.friend_request_names_for(&player),
                    "created": false,
                }));
            }
            if self.state.players.len() >= MAX_PLAYERS {
                return (503, json!({"error": "player limit reached"}));
            }
            let player = self.player_for(&player_id);
            if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
                self.rename_player(&player_id, name);
            }
            if let Some(country) = obj.get("country").and_then(|v| v.as_str()) {
                self.set_country(&player_id, country);
            }
            let player = self.state.players.get(&player_id).cloned().unwrap_or(player);
            let country = if player.country.is_empty() { "PL".to_string() } else { player.country.clone() };
            return (200, json!({
                "playerId": player_id,
                "pid": player.pid,
                "ubiId": player.ubi_id,
                "name": player.name,
                "country": country,
                "countryId": country_id(&country),
                "friends": player.friends,
                "friendNames": self.friend_names_for(&player),
                "requests": self.friend_requests_json(&player),
                "requestNames": self.friend_request_names_for(&player),
                "created": true,
            }));
        }
        if path == "/api/profile" && method == "GET" {
            let player_id = match query.get("playerId") {
                Some(v) => v.trim().to_string(),
                None => String::new(),
            };
            if !valid_player_id(&player_id) {
                return (400, json!({"error": "bad playerId"}));
            }
            let Some(player) = self.state.players.get(&player_id) else {
                return (404, json!({"error": "unknown player"}));
            };
            let country = if player.country.is_empty() { "PL".to_string() } else { player.country.clone() };
            return (200, json!({
                "playerId": player_id,
                "name": player.name,
                "country": country,
                "countryId": country_id(&country),
                "friends": player.friends,
                "friendNames": self.friend_names_for(player),
                "requests": self.friend_requests_json(player),
                "requestNames": self.friend_request_names_for(player),
                "stats": player.stats,
            }));
        }
        if path == "/api/stats" && method == "POST" {
            let body = match Self::parse_json_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let obj = match body.as_object() {
                Some(o) => o,
                None => return (400, json!({"error": "bad body"})),
            };
            let claimed = obj.get("playerId").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if !valid_player_id(&claimed) {
                return (400, json!({"error": "bad playerId"}));
            }
            let player_id = match api_actor(headers, &claimed) {
                Ok(id) => id,
                Err(e) => return e,
            };
            self.player_for(&player_id);
            let num = |key: &str| -> Option<f64> {
                obj.get(key).and_then(|v| v.as_f64()).filter(|v| v.is_finite() && *v >= 0.0 && *v <= 1e12)
            };
            let p = self.state.players.get_mut(&player_id).unwrap();
            if let Some(v) = num("lums") { p.stats.currency = v.round() as i64; }
            if let Some(v) = num("distance") { p.stats.run_distance = v.round() as i64; }
            if let Some(v) = num("deaths") { p.stats.deaths = v.round() as i64; }
            if let Some(v) = num("jumps") { p.stats.jumps = v.round() as i64; }
            if let Some(v) = num("kills") { p.stats.kills = v.round() as i64; }
            if let Some(v) = num("bronze") { p.stats.bronze = v.round() as u32; }
            if let Some(v) = num("silver") { p.stats.silver = v.round() as u32; }
            if let Some(v) = num("gold") { p.stats.gold = v.round() as u32; }
            if let Some(v) = num("diamond") { p.stats.diamond = v.round() as u32; }
            let stats = p.stats.clone();
            self.save();
            return (200, json!({"playerId": player_id, "stats": stats}));
        }
        if path == "/api/friends" && method == "POST" {
            let body = match Self::parse_json_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let obj = match body.as_object() {
                Some(o) => o,
                None => return (400, json!({"error": "bad body"})),
            };
            let claimed = obj.get("playerId").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let friend_id = obj.get("friendId").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let friend_name = obj.get("friendName").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if !valid_player_id(&claimed) {
                return (400, json!({"error": "bad playerId"}));
            }
            let player_id = match api_actor(headers, &claimed) {
                Ok(id) => id,
                Err(e) => return e,
            };
            let action = obj.get("action").and_then(|v| v.as_str()).unwrap_or("");
            if !matches!(action, "add" | "request" | "accept" | "reject" | "remove" | "cancel") {
                return (400, json!({"error": "bad action"}));
            }
            self.player_for(&player_id);
            let Some(target_id) = self.resolve_player_target(&friend_id, &friend_name) else {
                return (404, json!({"error": "unknown player"}));
            };
            if !valid_player_id(&target_id) {
                return (400, json!({"error": "bad playerId"}));
            }
            if player_id == target_id {
                return (400, json!({"error": "cannot friend self"}));
            }
            let mut status = "ok";
            match action {
                "add" | "request" => {
                    status = self.request_friend(&player_id, &target_id);
                }
                "accept" => {
                    let pending = self
                        .state
                        .players
                        .get(&player_id)
                        .map(|p| p.friend_requests.iter().any(|f| f == &target_id))
                        .unwrap_or(false);
                    if !pending {
                        return (400, json!({"error": "no pending request"}));
                    }
                    if let Some(p) = self.state.players.get_mut(&player_id) {
                        p.friend_requests.retain(|f| f != &target_id);
                    }
                    if let Some(p) = self.state.players.get_mut(&target_id) {
                        p.friend_requests.retain(|f| f != &player_id);
                    }
                    self.add_friend_mutual(&player_id, &target_id);
                    status = "accepted";
                }
                "reject" => {
                    let pending = self
                        .state
                        .players
                        .get(&player_id)
                        .map(|p| p.friend_requests.iter().any(|f| f == &target_id))
                        .unwrap_or(false);
                    if !pending {
                        return (400, json!({"error": "no pending request"}));
                    }
                    if let Some(p) = self.state.players.get_mut(&player_id) {
                        p.friend_requests.retain(|f| f != &target_id);
                    }
                    status = "rejected";
                }
                "cancel" => {
                    if let Some(p) = self.state.players.get_mut(&target_id) {
                        p.friend_requests.retain(|f| f != &player_id);
                    }
                    status = "cancelled";
                }
                "remove" => {
                    if let Some(p) = self.state.players.get_mut(&player_id) {
                        p.friends.retain(|f| f != &target_id);
                        p.friend_requests.retain(|f| f != &target_id);
                    }
                    if let Some(p) = self.state.players.get_mut(&target_id) {
                        p.friends.retain(|f| f != &player_id);
                        p.friend_requests.retain(|f| f != &player_id);
                    }
                    status = "removed";
                }
                _ => {}
            }
            self.save();
            let player = self.state.players.get(&player_id).cloned().unwrap_or_else(|| self.player_for(&player_id));
            return (200, json!({
                "playerId": player_id,
                "friendId": target_id,
                "action": action,
                "status": status,
                "friends": player.friends,
                "friendNames": self.friend_names_for(&player),
                "requests": self.friend_requests_json(&player),
                "requestNames": self.friend_request_names_for(&player),
            }));
        }
        if path == "/api/challenges" && method == "GET" {
            let now = now_ms();
            if self.remember_active(now) {
                self.save();
            }
            let mut challenges = Vec::new();
            for frequency in ["daily", "weekly"] {
                let key = period_key_for(now, frequency);
                for expert in [false, true] {
                    let id = format!("{}-{}-{}", key, frequency, if expert { "expert" } else { "normal" });
                    if let Some(c) = self.resolve_challenge(&id) {
                        challenges.push(serde_json::to_value(&c).unwrap_or(Value::Null));
                    }
                }
            }
            return (200, json!({"now": now, "challenges": challenges}));
        }
        if path == "/api/archives" && method == "GET" {
            let frequency = query.get("frequency").map(|s| s.as_str());
            if let Some(f) = frequency {
                if !FREQUENCIES.contains(&f) {
                    return (400, json!({"error": "bad frequency"}));
                }
            }
            let count = match query.get("count") {
                None => None,
                Some(raw) => match raw.trim().parse::<i64>() {
                    Ok(n) => Some(n),
                    Err(_) => return (400, json!({"error": "bad count"})),
                },
            };
            let now = now_ms();
            return (200, json!({"now": now, "archives": self.archive_list(now, frequency, count)}));
        }
        if path == "/api/leaderboard" && method == "GET" {
            let id = query.get("challenge").cloned().unwrap_or_default();
            if self.resolve_challenge(&id).is_none() {
                return (404, json!({"error": "unknown challenge"}));
            }
            let limit_raw = query.get("limit").map(|s| s.trim().parse::<f64>().ok()).unwrap_or(Some(50.0));
            let limit = match limit_raw {
                Some(v) if v.is_finite() && v.fract() == 0.0 => (v as i64).clamp(1, 200) as usize,
                _ => 50,
            };
            let offset_raw = query.get("offset").map(|s| s.trim().parse::<f64>().ok()).unwrap_or(Some(0.0));
            let offset = match offset_raw {
                Some(v) if v.is_finite() && v.fract() == 0.0 => (v as i64).max(0) as usize,
                _ => 0,
            };
            let player_id = query.get("player").filter(|s| !s.is_empty()).map(|s| s.clone());
            let scope = query.get("scope").map(|s| s.trim().to_ascii_lowercase()).unwrap_or_else(|| "global".to_string());
            if !matches!(scope.as_str(), "global" | "friends" | "country") {
                return (400, json!({"error": "bad scope"}));
            }
            let country = if let Some(raw) = query.get("country") {
                match clean_country(raw) {
                    Some(c) => Some(c),
                    None => return (400, json!({"error": "bad country"})),
                }
            } else if scope == "country" {
                player_id.as_ref()
                    .and_then(|pid| self.state.players.get(pid))
                    .map(|p| p.country.clone())
                    .filter(|c| !c.is_empty())
            } else {
                None
            };
            return (200, self.leaderboard_value_scoped(&id, limit, offset, player_id.as_deref(), &scope, country.as_deref()).unwrap_or(Value::Null));
        }
        if (path == "/api/leaderboard" || path == "/api/score") && method == "POST" {
            let body = match Self::parse_json_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let obj = match body.as_object() {
                Some(o) => o,
                None => return (400, json!({"error": "bad body"})),
            };
            let challenge_id = obj.get("challengeId").and_then(|v| v.as_str()).unwrap_or("");
            let challenge = match self.resolve_challenge(challenge_id) {
                Some(c) => c,
                None => return (404, json!({"error": "unknown challenge"})),
            };
            let now = now_ms();
            if now < challenge.start_at || now >= challenge.end_at {
                return (409, json!({"error": "challenge is not active"}));
            }
            let player_id_raw = obj.get("playerId").and_then(|v| v.as_str()).unwrap_or("");
            let name_raw = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_player_id(player_id_raw) {
                return (400, json!({"error": "bad playerId"}));
            }
            let player_id = match api_actor(headers, player_id_raw) {
                Ok(id) => id,
                Err(e) => return e,
            };
            if !valid_trimmed(&player_id, 128, false) || !valid_trimmed(name_raw, 40, true) {
                return (400, json!({"error": "bad name"}));
            }
            let mut fields = [0.0f64; 5];
            for (i, (key, max)) in LIMITS.iter().enumerate() {
                let val = match obj.get(*key) {
                    None | Some(Value::Null) => 0.0,
                    Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
                    Some(_) => f64::NAN,
                };
                if !val.is_finite() || val < 0.0 || val > *max {
                    return (400, json!({"error": format!("bad {}", key)}));
                }
                fields[i] = val;
            }
            self.player_for(&player_id);
            self.rename_player(&player_id, name_raw);
            let name = self.state.players.get(&player_id).map(|p| p.name.clone()).unwrap_or_else(|| name_raw.trim().to_string());
            let mut entry = Entry {
                player_id: player_id.clone(),
                name,
                time_ms: fields[0].round() as i64,
                distance: fields[1].round() as i64,
                lums: fields[2].round() as i64,
                deaths: fields[3].round() as i64,
                restarts: fields[4].round() as i64,
                completed: obj.get("completed").map(|v| v == &Value::Bool(true)).unwrap_or(false),
                submitted_at: now,
                attempts: 1,
            };
            let saved_entry;
            let improved;
            {
                let scores = self.state.scores.entry(challenge_id.to_string()).or_default();
                let prev = scores.get(&player_id).cloned();
                improved = better(&challenge, &entry, prev.as_ref());
                if improved {
                    entry.attempts = prev.as_ref().map(|p| p.attempts).unwrap_or(0) + 1;
                    scores.insert(player_id.clone(), entry.clone());
                } else if let Some(p) = scores.get_mut(&player_id) {
                    p.attempts = p.attempts.max(1) + 1;
                    p.name = entry.name.clone();
                }
                saved_entry = scores.get(&player_id).cloned().unwrap_or(entry.clone());
            }
            self.save();
            let mut board = self.leaderboard_value(challenge_id, 50, 0, Some(&player_id)).unwrap_or(Value::Null);
            if let Value::Object(ref mut b) = board {
                b.insert("improved".to_string(), json!(improved));
                b.insert("entry".to_string(), serde_json::to_value(saved_entry).unwrap_or(Value::Null));
            }
            return (200, board);
        }
        if let Some(rest) = path.strip_prefix("/api/player/") {
            if method == "GET" && !rest.contains('/') {
                let player_id = match percent_decode(rest) {
                    Ok(s) => s,
                    Err(_) => return (400, json!({"error": "bad player id"})),
                };
                if !valid_player_id(&player_id) {
                    return (400, json!({"error": "bad player id"}));
                }
                let mut boards: Vec<(i64, Value)> = Vec::new();
                for (challenge_id, scores) in &self.state.scores {
                    if !scores.contains_key(&player_id) {
                        continue;
                    }
                    let challenge = match self.resolve_challenge(challenge_id) {
                        Some(c) => c,
                        None => continue,
                    };
                    if let Some(board) = self.leaderboard_value(challenge_id, 1, 0, Some(&player_id)) {
                        let me = board.get("me").cloned().unwrap_or(Value::Null);
                        if me.is_object() {
                            boards.push((
                                challenge.start_at,
                                json!({
                                    "challengeId": challenge_id,
                                    "challenge": serde_json::to_value(&challenge).unwrap_or(Value::Null),
                                    "rank": me.get("rank").cloned().unwrap_or(Value::Null),
                                    "total": board.get("total").cloned().unwrap_or(json!(0)),
                                    "entry": me,
                                }),
                            ));
                        }
                    }
                }
                boards.sort_by(|a, b| b.0.cmp(&a.0));
                let name = self.state.players.get(&player_id).map(|p| json!(p.name))
                    .or_else(|| boards.first().and_then(|(_, b)| b.get("entry")).and_then(|e| e.get("name")).cloned())
                    .unwrap_or(Value::Null);
                return (200, json!({
                    "playerId": player_id,
                    "name": name,
                    "boards": boards.into_iter().map(|(_, b)| b).collect::<Vec<_>>(),
                }));
            }
        }
        if path == "/api/admin/state" && method == "GET" {
            if !self.admin_allowed(headers) {
                return (403, json!({"error": "admin token required"}));
            }
            let scored_challenges = self.state.scores.values().filter(|s| !s.is_empty()).count();
            let scores: usize = self.state.scores.values().map(|s| s.len()).sum();
            return (200, json!({
                "version": self.state.version,
                "challenges": self.state.challenges.len(),
                "scoredChallenges": scored_challenges,
                "scores": scores,
                "overrides": self.state.overrides,
                "dataFile": self.data_file.to_string_lossy(),
            }));
        }
        if path == "/api/admin/pin" && method == "POST" {
            if !self.admin_allowed(headers) {
                return (403, json!({"error": "admin token required"}));
            }
            let body = match Self::parse_json_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let obj = match body.as_object() {
                Some(o) => o,
                None => return (400, json!({"error": "bad body"})),
            };
            let frequency = obj.get("frequency").and_then(|v| v.as_str()).unwrap_or("");
            let expert = obj.get("expert") == Some(&Value::Bool(true));
            if !FREQUENCIES.contains(&frequency) {
                return (400, json!({"error": "bad frequency"}));
            }
            let metric = obj.get("metric").and_then(|v| v.as_str()).unwrap_or("");
            if !METRICS.contains(&metric) {
                return (400, json!({"error": "bad metric"}));
            }
            let map = obj.get("map").and_then(|v| v.as_str()).unwrap_or("");
            let rule = obj.get("rule").and_then(|v| v.as_str()).unwrap_or("");
            if !valid_trimmed(map, 128, false) {
                return (400, json!({"error": "bad map"}));
            }
            if !valid_trimmed(rule, 128, false) {
                return (400, json!({"error": "bad rule"}));
            }
            let title = obj.get("title").and_then(|v| v.as_str()).map(|s| s.trim());
            let now = now_ms();
            let key = period_key_for(now, frequency);
            let id = format!("{}-{}-{}", key, frequency, if expert { "expert" } else { "normal" });
            let override_val = Override {
                map: map.trim().to_string(),
                rule: rule.trim().to_string(),
                metric: metric.to_string(),
                title: title.filter(|s| !s.is_empty()).map(|s| s.chars().take(80).collect()),
            };
            self.state.overrides.insert(id.clone(), override_val.clone());
            if let Some(base) = build_challenge(&id, &self.cfg, &self.seed) {
                let merged = override_val.apply(&base);
                self.state.challenges.insert(id.clone(), merged);
            }
            self.save();
            let challenge = self.state.challenges.get(&id).cloned();
            return (200, json!({"challenge": challenge}));
        }
        if path == "/api/admin/pin" && method == "DELETE" {
            if !self.admin_allowed(headers) {
                return (403, json!({"error": "admin token required"}));
            }
            let id = query.get("challenge").cloned().unwrap_or_default();
            if !self.state.overrides.contains_key(&id) {
                return (404, json!({"error": "no override for challenge"}));
            }
            self.state.overrides.remove(&id);
            let base = build_challenge(&id, &self.cfg, &self.seed);
            match &base {
                Some(b) => {
                    self.state.challenges.insert(id.clone(), b.clone());
                }
                None => {
                    self.state.challenges.remove(&id);
                }
            }
            self.save();
            return (200, json!({"cleared": id, "challenge": base}));
        }
        if path == "/api/admin/reset" && method == "POST" {
            if !self.admin_allowed(headers) {
                return (403, json!({"error": "admin token required"}));
            }
            let body = match Self::parse_json_body(body) {
                Ok(v) => v,
                Err(e) => return e,
            };
            let obj = body.as_object();
            let id = obj.and_then(|o| o.get("challengeId"));
            if id.is_none() || id == Some(&Value::String("*".to_string())) {
                self.state.scores.clear();
                self.save();
                return (200, json!({"cleared": "*"}));
            }
            let id = match id.and_then(|v| v.as_str()) {
                Some(s) => s,
                None => return (400, json!({"error": "bad challengeId"})),
            };
            let had = self.state.scores.remove(id).is_some();
            self.save();
            return (200, json!({"cleared": id, "had": had}));
        }
        if let Some(key) = path.strip_prefix("/api/ubistorage/") {
            return (200, json!({"key": key, "data": ""}));
        }
        if path.starts_with("/api/") {
            return (405, json!({"error": "not found"}));
        }
        (404, json!({"error": "not found"}))
    }
}

fn split_player_name(raw: &str) -> (String, Option<String>) {
    if let Some((display, suffix)) = raw.rsplit_once('#') {
        let suffix = suffix.trim();
        if !display.trim().is_empty()
            && (6..=32).contains(&suffix.len())
            && suffix.chars().all(|c| c.is_ascii_hexdigit())
        {
            return (display.trim().to_string(), Some(suffix.to_ascii_lowercase()));
        }
    }
    (raw.to_string(), None)
}

const COUNTRY_CODES: [&str; 251] = [
    "AF", "AX", "AL", "DZ", "AS", "AD", "AO", "AI", "AQ", "AG", "AR", "AM", "AW", "AU", "AT", "AZ", "BS", "BH", "BD", "BB",
    "BY", "BE", "BZ", "BJ", "BM", "BT", "BO", "BQ", "BA", "BW", "BV", "BR", "IO", "BN", "BG", "BF", "BI", "KH", "CM", "CA",
    "CV", "KY", "CF", "TD", "CL", "CN", "CX", "CC", "CO", "KM", "CG", "CD", "CK", "CR", "CI", "HR", "CU", "CW", "CY", "CZ",
    "DK", "DJ", "DM", "DO", "EC", "EG", "SV", "GQ", "ER", "EE", "ET", "FK", "FO", "FJ", "FI", "FR", "GF", "PF", "TF", "GA",
    "GM", "GE", "DE", "GH", "GI", "GR", "GL", "GD", "GP", "GU", "GT", "GG", "GN", "GW", "GY", "HT", "HM", "VA", "HN", "HK",
    "HU", "IS", "IN", "ID", "IR", "IQ", "IE", "IM", "IL", "IT", "JM", "JP", "JE", "JO", "KZ", "KE", "KI", "KP", "KR", "KW",
    "KG", "LA", "LV", "LB", "LS", "LR", "LY", "LI", "LT", "LU", "MO", "MK", "MG", "MW", "MY", "MV", "ML", "MT", "MH", "MQ",
    "MR", "MU", "YT", "MX", "FM", "MD", "MC", "MN", "ME", "MS", "MA", "MZ", "MM", "NA", "NR", "NP", "NL", "NC", "NZ", "NI",
    "NE", "NG", "NU", "NF", "MP", "NO", "OM", "PK", "PW", "PS", "PA", "PG", "PY", "PE", "PH", "PN", "PL", "PT", "PR", "QA",
    "RE", "RO", "RU", "RW", "BL", "SH", "KN", "LC", "MF", "PM", "VC", "WS", "SM", "ST", "SA", "SN", "RS", "SC", "SL", "SG",
    "SX", "SK", "SI", "SB", "SO", "ZA", "GS", "SS", "ES", "LK", "SD", "SR", "SJ", "SZ", "SE", "CH", "SY", "TW", "TJ", "TZ",
    "TH", "TL", "TG", "TK", "TO", "TT", "TN", "TR", "TM", "TC", "TV", "UG", "UA", "AE", "GB", "US", "UM", "UY", "UZ", "VU",
    "VE", "VN", "VG", "VI", "WF", "EH", "YE", "ZM", "ZW", "AN", "XX",
];

fn country_id(raw: &str) -> u16 {
    let code = raw.trim().to_ascii_uppercase();
    COUNTRY_CODES.iter().position(|c| *c == code).map(|i| (i + 1) as u16).unwrap_or(0)
}

fn parse_save_profile(params: &[u8]) -> Option<PlayerStats> {
    if params.len() < 33 {
        return None;
    }
    Some(PlayerStats {
        level: params[4] as i8 as i32,
        currency: i32::from_le_bytes([params[5], params[6], params[7], params[8]]) as i64,
        costume: u32::from_le_bytes([params[9], params[10], params[11], params[12]]),
        bronze: u16::from_le_bytes([params[13], params[14]]) as u32,
        silver: u16::from_le_bytes([params[15], params[16]]) as u32,
        gold: u16::from_le_bytes([params[17], params[18]]) as u32,
        diamond: u16::from_le_bytes([params[19], params[20]]) as u32,
        run_distance: u32::from_le_bytes([params[21], params[22], params[23], params[24]]) as i64,
        kills: u16::from_le_bytes([params[25], params[26]]) as i64,
        jumps: u32::from_le_bytes([params[27], params[28], params[29], params[30]]) as i64,
        deaths: u16::from_le_bytes([params[31], params[32]]) as i64,
    })
}

fn entry_score(c: &Challenge, e: &Entry) -> f32 {
    if c.metric == "time" {
        if e.completed && e.time_ms > 0 {
            e.time_ms as f32 / 1000.0
        } else {
            0.0
        }
    } else {
        metric_value(e, &c.metric) as f32
    }
}

/// Bronze..diamond medal cut-offs derived from the current board (top score
/// sets the scale). Time is lower-is-better, so its thresholds descend.
fn medal_thresholds(c: &Challenge, ranked: &[(usize, Entry)]) -> [f32; 4] {
    let values: Vec<f32> = ranked.iter().map(|(_, e)| entry_score(c, e)).filter(|v| *v > 0.0).collect();
    if values.is_empty() {
        return match c.metric.as_str() {
            "time" => [180.0, 120.0, 90.0, 60.0],
            "distance" => [300.0, 600.0, 900.0, 1200.0],
            _ => [200.0, 400.0, 600.0, 800.0],
        };
    }
    if c.metric == "time" {
        let best = values.iter().cloned().fold(f32::INFINITY, f32::min);
        [best * 2.2, best * 1.7, best * 1.3, best * 1.05]
    } else {
        let top = values.iter().cloned().fold(0.0f32, f32::max);
        [top * 0.25, top * 0.5, top * 0.75, top * 0.9]
    }
}

/// Medal enum returned by SaveScore: 0 bronze, 1 silver, 2 gold, 3 diamond.
fn medal_tier(metric: &str, score: f32, thresholds: &[f32; 4]) -> u32 {
    if !(score > 0.0) {
        return 0;
    }
    let mut tier = 0u32;
    for (i, t) in thresholds.iter().enumerate() {
        let ok = if metric == "time" { score <= *t } else { score >= *t };
        if ok {
            tier = i as u32;
        } else if metric == "time" {
            break;
        }
    }
    tier
}

fn clean_country(raw: &str) -> Option<String> {
    let c = raw.trim();
    if c.len() == 2 && c.chars().all(|ch| ch.is_ascii_alphabetic()) {
        let code = c.to_ascii_uppercase();
        if COUNTRY_CODES.contains(&code.as_str()) {
            return Some(code);
        }
    }
    None
}

/// A display name: trimmed, 1..=40 printable ASCII characters.
fn clean_display_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    if name.is_empty() || name.len() > 40 || !name.chars().all(|c| (' '..='~').contains(&c)) {
        return None;
    }
    Some(name.to_string())
}

fn valid_trimmed(s: &str, max: usize, printable: bool) -> bool {
    let t = s.trim();
    if t.is_empty() || t.len() > max {
        return false;
    }
    if printable {
        t.chars().all(|c| (' '..='~').contains(&c))
    } else {
        t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | ' ' | '-'))
    }
}

fn valid_player_id(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty()
        && t.len() <= 128
        && t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

/// Mutating API routes act on the player identified by the runtime-injected
/// token header, never on a guest-supplied id alone.
fn api_actor(headers: &HashMap<String, String>, claimed: &str) -> Result<String, (u16, Value)> {
    let token = headers.get("x-player-token").map(|s| s.trim()).unwrap_or("");
    if token.is_empty() {
        return Err((401, json!({"error": "missing player token"})));
    }
    if !valid_player_id(token) {
        return Err((401, json!({"error": "bad player token"})));
    }
    let claimed = claimed.trim();
    if !claimed.is_empty() && claimed != token {
        return Err((403, json!({"error": "playerId mismatch"})));
    }
    Ok(token.to_string())
}

fn hex_preview(bytes: &[u8], cap: usize) -> String {
    let mut out = hex_encode(&bytes[..bytes.len().min(cap)]);
    if bytes.len() > cap {
        out.push_str("...");
    }
    out
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn redacted_headers(headers: &HashMap<String, String>) -> HashMap<String, String> {
    let mut out = headers.clone();
    for k in ["x-player-token", "x-admin-token", "authorization", "cookie"] {
        if out.contains_key(k) {
            out.insert(k.to_string(), "<redacted>".to_string());
        }
    }
    out
}

fn valid_ubistorage_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.chars().all(|c| c.is_ascii_hexdigit() || c == '_')
        && key.chars().any(|c| c.is_ascii_hexdigit())
}

fn percent_decode(s: &str) -> Result<String, ()> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 2 >= b.len() {
                return Err(());
            }
            let hi = (b[i + 1] as char).to_digit(16).ok_or(())?;
            let lo = (b[i + 2] as char).to_digit(16).ok_or(())?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

// ---- PRUDP / RMC / OLS ----------------------------------------------------
const PRUDP_CHECKSUM_BASE: u8 = 0x79;
const PRUDP_PID: u32 = 1000;
const PRUDP_CRYPTO_KEY: &[u8] = b"CD&ML";

fn u32_le(b: &[u8], o: usize) -> u32 {
    if o + 4 > b.len() {
        return 0;
    }
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn f32_le(b: &[u8], o: usize) -> f32 {
    if o + 4 > b.len() {
        return 0.0;
    }
    f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn u64_le(b: &[u8], o: usize) -> u64 {
    if o + 8 > b.len() {
        return 0;
    }
    u64::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3], b[o + 4], b[o + 5], b[o + 6], b[o + 7]])
}

// RMC string: u16 length including trailing NUL, then bytes (NUL-padded).
fn rmc_string(b: &[u8], off: &mut usize) -> Option<String> {
    if *off + 2 > b.len() {
        return None;
    }
    let len = u16::from_le_bytes([b[*off], b[*off + 1]]) as usize;
    *off += 2;
    if len == 0 {
        return Some(String::new());
    }
    if *off + len > b.len() {
        return None;
    }
    let mut bytes = &b[*off..*off + len];
    *off += len;
    while bytes.last() == Some(&0) {
        bytes = &bytes[..bytes.len() - 1];
    }
    Some(String::from_utf8_lossy(bytes).to_string())
}

fn hex_encode(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{:02x}", x);
    }
    s
}

fn base64_encode(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        let b0 = b[i] as u32;
        let b1 = if i + 1 < b.len() { b[i + 1] as u32 } else { 0 };
        let b2 = if i + 2 < b.len() { b[i + 2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if i + 1 < b.len() { T[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if i + 2 < b.len() { T[(n & 63) as usize] as char } else { '=' });
        i += 3;
    }
    out
}

fn prudp_checksum4(bytes: &[u8]) -> u32 {
    let padded_len = (bytes.len() + 3) & !3;
    let mut sum: u32 = PRUDP_CHECKSUM_BASE as u32;
    let mut i = 0;
    while i < padded_len {
        let mut w = [0u8; 4];
        for k in 0..4 {
            if i + k < bytes.len() {
                w[k] = bytes[i + k];
            }
        }
        sum = sum.wrapping_add(u32::from_le_bytes(w));
        i += 4;
    }
    sum
}

fn prudp_append_checksum4(header: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(header.len() + 4);
    out.extend_from_slice(header);
    out.extend_from_slice(&prudp_checksum4(header).to_le_bytes());
    out
}

fn prudp_ack(pkt: &[u8], typ: u8, session: u8, signature: u32, sequence: u16) -> Vec<u8> {
    let has_conn_signature = typ == 0 || typ == 1;
    let mut header = vec![0u8; 10 + if has_conn_signature { 4 } else { 0 }];
    header[0] = pkt[1];
    header[1] = pkt[0];
    header[2] = typ | 0x08;
    header[3] = session;
    header[4..8].copy_from_slice(&signature.to_le_bytes());
    header[8..10].copy_from_slice(&sequence.to_le_bytes());
    prudp_append_checksum4(&header)
}

fn prudp_data_ack(pkt: &[u8], session: &Session) -> Vec<u8> {
    let mut header = vec![0u8; 13];
    header[0] = pkt[1];
    header[1] = pkt[0];
    header[2] = 2 | ((1 | 8) << 3);
    header[3] = session.server_session;
    header[4..8].copy_from_slice(&session.client_sig.to_le_bytes());
    let sequence = u16::from_le_bytes([pkt[8], pkt.get(9).copied().unwrap_or(0)]);
    header[8..10].copy_from_slice(&sequence.to_le_bytes());
    header[10] = pkt.get(10).copied().unwrap_or(0);
    prudp_append_checksum4(&header)
}

fn prudp_rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut s = [0u8; 256];
    for (i, x) in s.iter_mut().enumerate() {
        *x = i as u8;
    }
    let mut j: u8 = 0;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, j as usize);
    }
    let mut out = Vec::with_capacity(data.len());
    let mut i: u8 = 0;
    j = 0;
    for x in data {
        i = i.wrapping_add(1);
        j = j.wrapping_add(s[i as usize]);
        s.swap(i as usize, j as usize);
        let k = s[(s[i as usize].wrapping_add(s[j as usize])) as usize];
        out.push(x ^ k);
    }
    out
}

struct RmcWriter {
    a: Vec<u8>,
}

impl RmcWriter {
    fn new() -> Self {
        RmcWriter { a: Vec::new() }
    }
    fn u8(mut self, v: u8) -> Self {
        self.a.push(v);
        self
    }
    fn u16(mut self, v: u16) -> Self {
        self.a.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(mut self, v: u32) -> Self {
        self.a.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f32(mut self, v: f32) -> Self {
        self.a.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u64(mut self, v: u64) -> Self {
        self.a.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn bytes(mut self, b: &[u8]) -> Self {
        self.a.extend_from_slice(b);
        self
    }
    fn str(mut self, text: &str) -> Self {
        if text.is_empty() {
            return self.u16(0);
        }
        let e = text.as_bytes();
        self.a.extend_from_slice(&((e.len() as u16).wrapping_add(1)).to_le_bytes());
        self.a.extend_from_slice(e);
        self.a.push(0);
        self
    }
    fn out(self) -> Vec<u8> {
        self.a
    }
}

fn rmc_protocol_id(w: RmcWriter, proto: u32) -> RmcWriter {
    if proto < 0x7f {
        w.u8(proto as u8)
    } else {
        w.u8(0x7f).u16(proto as u16)
    }
}

fn rmc_response(proto: u32, call_id: u32, method_id: u32, data: &[u8]) -> Vec<u8> {
    let mut w = rmc_protocol_id(RmcWriter::new().u32(0), proto);
    w = w.u8(1).u32(call_id).u32(method_id | 0x8000).bytes(data);
    let mut out = w.out();
    let len = (out.len() - 4) as u32;
    out[0..4].copy_from_slice(&len.to_le_bytes());
    out
}

fn rmc_error(proto: u32, call_id: u32, code: u32) -> Vec<u8> {
    let mut w = rmc_protocol_id(RmcWriter::new().u32(0), proto);
    w = w.u8(0).u32(code).u32(call_id);
    let mut out = w.out();
    let len = (out.len() - 4) as u32;
    out[0..4].copy_from_slice(&len.to_le_bytes());
    out
}

impl AppState {
    fn append_log_file(&self, name: &str, line: &str) {
        let path = self.data_dir.join(name);
        if let Ok(md) = fs::metadata(&path) {
            if md.len() > LOG_ROTATE_BYTES {
                let _ = fs::rename(&path, self.data_dir.join(format!("{}.1", name)));
            }
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{} {}", now_ms(), line);
        }
    }
    fn append_udp_log(&self, line: &str) {
        self.append_log_file("udp.log", line);
    }
    fn append_request_log(&self, line: &str) {
        self.append_log_file("requests.log", line);
    }

    fn ols_active_by_mode(&self, now: i64) -> [Option<Challenge>; 4] {
        let mut by_mode: [Option<Challenge>; 4] = [None, None, None, None];
        for c in active_challenges(now, &self.cfg, &self.seed) {
            let m = ols_mode_for_challenge(&c) as usize;
            if m < 4 {
                by_mode[m] = Some(c);
            }
        }
        by_mode
    }

    fn competition_medal_counts(&self, identity: &str, now: i64) -> [u16; 4] {
        let mut counts = [0u16; 4];
        for c in self.state.challenges.values() {
            if c.end_at > now {
                continue;
            }
            let Some(scores) = self.state.scores.get(&c.id) else { continue };
            if !scores.contains_key(identity) {
                continue;
            }
            let mode = ols_mode_for_challenge(c) as usize;
            if mode < 4 {
                counts[mode] = counts[mode].saturating_add(1);
            }
        }
        counts
    }

    fn ols_challenge_for_leaderboard_id(&self, id: u32, now: i64) -> Option<Challenge> {
        let active = active_challenges(now, &self.cfg, &self.seed);
        if let Some(c) = active.iter().find(|c| ols_challenge_numeric_id(c) == id) {
            return Some(c.clone());
        }
        let mode = match id {
            0xbb123f66 | 0xfffffffe => Some(0usize),
            0xfffffffd => Some(1usize),
            0xfffffffc => Some(2usize),
            0xfffffffb => Some(3usize),
            _ => None,
        }?;
        let by_mode = self.ols_active_by_mode(now);
        by_mode.get(mode).cloned().flatten()
    }

    fn qdatetime(w: RmcWriter, ms: i64) -> RmcWriter {
        let days = ms.div_euclid(DAY_MS);
        let (y, mo, d) = civil_from_days(days);
        let secs_in_day = ms.rem_euclid(DAY_MS) / 1000;
        let hour = secs_in_day / 3600;
        let minute = (secs_in_day % 3600) / 60;
        let sec = secs_in_day % 60;
        let v = ((y as u64) << 26) | (((mo as u64) & 0xff) << 22) | (((d as u64) & 0xff) << 17)
            | (((hour as u64) & 0xff) << 12) | (((minute as u64) & 0xff) << 6) | ((sec as u64) & 0xff);
        w.u64(v)
    }

    fn dispatch_rmc(&mut self, proto: u32, call_id: u32, method_id: u32, params: &[u8], session: &mut Session, client_key: &str, identity_hint: Option<&str>) -> Vec<u8> {
        let now = now_ms();
        if proto == 16 && method_id == 4 {
            // Login params: "Tracking", then the game's 32-hex machine hash.
            // That hash is derived from the client's synthetic MAC (browser
            // token or Windows per-user token), so it identifies the user.
            let mut off = 0usize;
            let _tag = rmc_string(params, &mut off);
            let machine = rmc_string(params, &mut off).unwrap_or_default();
            let identity = identity_hint
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .or_else(|| if machine.len() >= 8 { Some(machine.clone()) } else { None });
            let mut pid = PRUDP_PID;
            if let Some(id) = identity {
                session.identity = Some(id.clone());
                self.remember_identity(client_key, &id);
                self.append_udp_log(&format!("login identity={} machine={}", id, machine));
                pid = self.player_for(&id).pid;
            }
            let w = RmcWriter::new().u32(0x00010001).u32(pid).str("").u32(0).str(":/address=;port=0").str("");
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 16 && method_id == 2 {
            let identity = identity_hint
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.to_string())
                .or_else(|| session.identity.clone())
                .or_else(|| self.identity_by_ip.get(client_key).cloned());
            let mut pid = PRUDP_PID;
            if let Some(id) = identity {
                session.identity = Some(id.clone());
                self.remember_identity(client_key, &id);
                pid = self.player_for(&id).pid;
            }
            let w = RmcWriter::new().u32(0x00010001).u32(pid).str("").u32(0).str(":/address=;port=0").str("");
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 16 && method_id == 6 {
            let url = format!("prudp:/address={};port={};sid=14;type=2", self.public_host, self.udp_port);
            let w = RmcWriter::new().u32(0x00010001).u32(1).str(&url);
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 36 && method_id == 4 {
            let w = RmcWriter::new().u32(1).str("GAME_START");
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 36 && method_id == 3 {
            let mut w = RmcWriter::new();
            if params.len() >= 28 {
                w = w.bytes(&params[..28]);
            } else {
                w = w.u32(0).str("").str("").str("").str("");
            }
            let w = w.u32(1).u32(0);
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 36 && (method_id == 1 || method_id == 5) {
            return rmc_response(proto, call_id, method_id, &[]);
        }
        if proto == 29 && method_id == 11 {
            let count = u32_le(params, 0) as usize;
            let mut off = 4usize;
            let mut pairs: Vec<(String, u32)> = Vec::new();
            for _ in 0..count.min(256) {
                let Some(name) = rmc_string(params, &mut off) else { break };
                if let Some((_, p)) = self.state.players.iter().filter(|(_, p)| p.name == name).max_by_key(|(_, p)| p.pid) {
                    pairs.push((name, p.pid));
                }
            }
            self.append_udp_log(&format!("account lookup principal names={:?}", pairs));
            let mut w = RmcWriter::new().u32(pairs.len() as u32);
            for (name, pid) in pairs {
                w = w.str(&name).u32(pid);
            }
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 29 && method_id == 3 {
            let identity = self.identity_for(session, client_key, identity_hint);
            let player = self.player_for(&identity);
            let w = RmcWriter::new()
                .str(&player.ubi_id).str(&player.name).str("")
                .u32(1).u8(0).u8(0).u8(0)
                .str("player@example.com").u64(0).u32(0).str(if player.country.is_empty() { "PL" } else { &player.country })
                .u8(1).u8(0).str(&player.name).str(&player.name).str("en-US")
                .u32(0).u8(1);
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 49 {
            if method_id == 8 {
                // SetActionCompleted: three empty strings, i32, empty string, u32.
                let w = RmcWriter::new().str("").str("").str("").u32(0).str("").u32(0);
                return rmc_response(proto, call_id, method_id, &w.out());
            }
            let w = RmcWriter::new();
            let w = if method_id == 3 || method_id == 4 {
                w.u32(0)
            } else if method_id == 10 {
                w.str("testtoken")
            } else {
                w.u32(0)
            };
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 53 && (method_id == 6 || method_id == 9) {
            if method_id == 9 {
                let type_id = u32_le(params, 0);
                let content_id = (u32_le(params, 4) as u64) | ((u32_le(params, 8) as u64) << 32);
                let path = format!("/api/ubistorage/{:x}_{:x}", type_id, content_id);
                self.append_udp_log(&format!("userstorage method=9 type={} id={} -> http://127.0.0.1{}", type_id, content_id, path));
                let w = RmcWriter::new().str("http://").str(&self.public_host).str(&path);
                return rmc_response(proto, call_id, method_id, &w.out());
            }
            // SaveContentAndGetUploadInfo: request = properties qlist, size u32,
            // contentKey (typeID u32, contentID u64); reply = uploadInfo URL
            // (protocol, host, path), pendingID u64, headers qvector<string>.
            let size = u32_le(params, 4);
            let type_id = u32_le(params, 8);
            let content_id = if params.len() >= 20 {
                (u32_le(params, 12) as u64) | ((u32_le(params, 16) as u64) << 32)
            } else {
                0
            };
            let id = if content_id != 0 {
                content_id
            } else if self.last_save_id != 0 {
                self.last_save_id as u64
            } else {
                type_id as u64
            };
            let path = format!("/api/ubistorage/{:x}_{:x}", type_id, id);
            self.append_udp_log(&format!(
                "userstorage SaveContentAndGetUploadInfo type={} id={} size={} -> http://127.0.0.1{}",
                type_id, id, size, path
            ));
            let w = RmcWriter::new()
                .str("http://").str(&self.public_host).str(&path)
                .u64(id).u32(0);
            return rmc_response(proto, call_id, method_id, &w.out());
        }
        if proto == 200 {
            match method_id {
                1 => {
                    let w = RmcWriter::new().u32(0x5b).str("RaymanLegends").u32(0xffffffff);
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                2 => {
                    // SaveLocale request: locale, playerName. The Windows client
                    // appends "#<token>" to Uplay's username; strip that token
                    // into the identity and keep the clean display name.
                    let mut off = 0usize;
                    let _locale = rmc_string(params, &mut off);
                    if let Some(name) = rmc_string(params, &mut off) {
                        let raw = name.trim();
                        // The browser already carries its identity in x-player-token;
                        // never interpret a user-chosen display name as a token suffix.
                        let has_hint = identity_hint.filter(|s| !s.trim().is_empty()).is_some();
                        let (display, embedded) = if has_hint {
                            (raw.to_string(), None)
                        } else {
                            split_player_name(raw)
                        };
                        if let Some(display) = clean_display_name(&display) {
                            let identity = if let Some(token) = embedded {
                                session.identity = Some(token.clone());
                                self.remember_identity(client_key, &token);
                                token
                            } else {
                                self.identity_for(session, client_key, identity_hint)
                            };
                            self.player_for(&identity);
                            if self.rename_player(&identity, &display) {
                                self.append_udp_log(&format!("player name={} identity={}", display, identity));
                            }
                        }
                    }
                    return rmc_response(proto, call_id, method_id, &[]);
                }
                3 => {
                    let identity = self.identity_for(session, client_key, identity_hint);
                    self.player_for(&identity);
                    if let Some(st) = parse_save_profile(params) {
                        if let Some(p) = self.state.players.get_mut(&identity) {
                            p.stats = st;
                        }
                        self.save();
                        self.append_udp_log(&format!("ols saveprofile identity={} raw={}", identity, hex_preview(params, 128)));
                    }
                    let medals = self.competition_medal_counts(&identity, now);
                    let w = RmcWriter::new()
                        .u16(medals[0])
                        .u16(medals[1])
                        .u16(medals[2])
                        .u16(medals[3])
                        .u8(0);
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                4 => {
                    let pid = u32_le(params, 0);
                    let w = RmcWriter::new().bytes(&self.rich_profile_bytes(pid, now));
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                5 => {
                    let count = u32_le(params, 0) as usize;
                    let mut pids = Vec::new();
                    for i in 0..count.min(256) {
                        let off = 4 + i * 8;
                        if off + 4 <= params.len() {
                            pids.push(u32_le(params, off));
                        }
                    }
                    if pids.is_empty() {
                        let identity = self.identity_for(session, client_key, identity_hint);
                        if let Some(p) = self.state.players.get(&identity) {
                            for fid in &p.friends {
                                if let Some(fp) = self.state.players.get(fid) {
                                    pids.push(fp.pid);
                                }
                            }
                        }
                    }
                    let mut rows = Vec::new();
                    for pid in pids {
                        if let Some(p) = self.player_by_pid(pid) {
                            rows.push(p.clone());
                        }
                    }
                    let mut w = RmcWriter::new().u32(rows.len() as u32);
                    for p in &rows {
                        let country = if p.country.is_empty() { country_id("PL") } else { country_id(&p.country) } as u32;
                        w = w.u32(p.pid).str(&p.name).u32(p.stats.costume).u32(country).u8(p.stats.level.clamp(0, 255) as u8);
                    }
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                6 => {
                    let identity = self.identity_for(session, client_key, identity_hint);
                    let p = self.player_for(&identity);
                    let country = if p.country.is_empty() { country_id("PL") } else { country_id(&p.country) } as u32;
                    let w = RmcWriter::new()
                        .u32(1)
                        .u32(p.pid)
                        .str(&p.name)
                        .u32(p.stats.costume)
                        .u32(country)
                        .u8(p.stats.level.clamp(0, 255) as u8);
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                7 => {
                    let message_type = u32_le(params, 0) as i8;
                    let mut off = 4usize;
                    let receiver_count = if off + 4 <= params.len() { (u32_le(params, off) as usize).min(256) } else { 0 };
                    off += 4;
                    let mut receivers = Vec::new();
                    for _ in 0..receiver_count {
                        if off + 4 > params.len() {
                            break;
                        }
                        receivers.push(u32_le(params, off));
                        off += 4;
                    }
                    let attr_count = if off + 4 <= params.len() {
                        let n = (u32_le(params, off) as usize).min(256);
                        off += 4;
                        n
                    } else {
                        0
                    };
                    let mut attributes = Vec::new();
                    for _ in 0..attr_count {
                        if off + 5 > params.len() {
                            break;
                        }
                        attributes.push(OlsAttribute {
                            attribute_type: params[off] as i8,
                            attribute_value: u32_le(params, off + 1),
                        });
                        off += 5;
                    }
                    let identity = self.identity_for(session, client_key, identity_hint);
                    let sender = self.player_for(&identity);
                    if receivers.is_empty() {
                        receivers.push(sender.pid);
                    }
                    let message = OlsMessage {
                        message_type,
                        date: now,
                        attributes,
                        ..Default::default()
                    };
                    for pid in &receivers {
                        let list = self.state.messages.entry(*pid).or_default();
                        if list.len() >= 50 {
                            list.remove(0);
                        }
                        list.push(message.clone());
                    }
                    self.append_udp_log(&format!(
                        "ols createmessage type={} receivers={} identity={}",
                        message_type,
                        receivers.len(),
                        identity
                    ));
                    self.save();
                    return rmc_response(proto, call_id, method_id, &[]);
                }
                8 => {
                    let identity = self.identity_for(session, client_key, identity_hint);
                    let pid = self.player_for(&identity).pid;
                    let messages = self.state.messages.remove(&pid).unwrap_or_default();
                    if !messages.is_empty() {
                        self.save();
                    }
                    let mut w = RmcWriter::new().u32(messages.len() as u32);
                    for m in &messages {
                        w = w
                            .u8(m.message_type as u8)
                            .u8(m.prompt as u8)
                            .u8(m.drc as u8)
                            .u8(m.bloomberg as u8);
                        w = Self::qdatetime(w, m.date);
                        w = w.u32(m.duration).str(&m.title).str(&m.body);
                        w = w.u32(m.buttons.len() as u32);
                        for b in &m.buttons {
                            w = w.str(b);
                        }
                        w = w.u32(m.attributes.len() as u32);
                        for a in &m.attributes {
                            w = w.u8(a.attribute_type as u8).u32(a.attribute_value);
                        }
                    }
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                9 => {
                    let id = u32_le(params, 0);
                    self.append_udp_log(&format!("ols leaderboard id={}", id));
                    let stats_kind = match id {
                        0x45d0e9ee => Some(("cups", 2u32)),
                        0x969f8166 => Some(("kills", 2u32)),
                        0x0be12161 => Some(("jumps", 2u32)),
                        0xcf5067b1 => Some(("fails", 2u32)),
                        0xd5504a01 => Some(("lums", 2u32)),
                        0x49f05104 => Some(("distance", 1u32)),
                        _ => None,
                    };
                    if let Some((kind, unit)) = stats_kind {
                        let w = RmcWriter::new().bytes(&self.stats_leaderboard_body(kind, unit));
                        return rmc_response(proto, call_id, method_id, &w.out());
                    }
                    let challenge = self.ols_challenge_for_leaderboard_id(id, now);
                    let (entries, total) = match &challenge {
                        Some(c) => {
                            let ranked = rank_entries(c, self.ranked_map(&c.id).as_ref());
                            let total = ranked.len();
                            (ranked, total)
                        }
                        None => (Vec::new(), 0),
                    };
                    let mut w = RmcWriter::new().u32(entries.len() as u32);
                    for (rank, e) in &entries {
                        let v = challenge.as_ref().map(|c| entry_score(c, e)).unwrap_or(0.0);
                        let (row_pid, costume, country) = match self.state.players.get(&e.player_id) {
                            Some(p) => (
                                p.pid,
                                p.stats.costume,
                                if p.country.is_empty() { country_id("PL") } else { country_id(&p.country) } as u32,
                            ),
                            None => (PRUDP_PID, 0, 0),
                        };
                        w = w.u32(row_pid).str(&e.name).f32(v).u32(*rank as u32).u32(costume).u32(0).u32(country);
                    }
                    let unit = match &challenge {
                        Some(c) if c.metric == "time" => 0u32,
                        Some(c) if c.metric == "distance" => 1u32,
                        _ => 2u32,
                    };
                    let w = w.u32(0).u32(0).u32(unit).u32(total as u32).u8(1);
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                10 => {
                    let id = u32_le(params, 0);
                    self.append_udp_log(&format!(
                        "ols smartselection id={} len={} params={}",
                        id, params.len(), hex_encode(params)
                    ));
                    let (ghosts, participants, cid) = match self.ols_challenge_for_leaderboard_id(id, now) {
                        Some(c) => {
                            let ranked = rank_entries(&c, self.ranked_map(&c.id).as_ref());
                            let total = ranked.len();
                            let mut rows = Vec::new();
                            for (rank, e) in ranked.iter().take(5) {
                                let (pid, costume, country, level) = match self.state.players.get(&e.player_id) {
                                    Some(p) => (
                                        p.pid,
                                        p.stats.costume,
                                        if p.country.is_empty() { country_id("PL") } else { country_id(&p.country) } as u32,
                                        p.stats.level.clamp(1, 255) as u32,
                                    ),
                                    None => (PRUDP_PID, 0, 0, 1),
                                };
                                rows.push((pid, e.name.clone(), *rank, costume, country, level, entry_score(&c, e)));
                            }
                            (rows, total, ols_challenge_numeric_id(&c) as u64)
                        }
                        None => (Vec::new(), 0, 0u64),
                    };
                    let mut w = RmcWriter::new().u32(ghosts.len() as u32);
                    for (pid, name, rank, costume, country, level, score) in ghosts {
                        let ghost_id = (cid << 32) | pid as u64;
                        w = w.u32(pid).str(&name).u64(ghost_id).u32(costume).u32(country)
                            .u32(level).u32(rank as u32).f32(score);
                    }
                    w = w.u32(0).u32(participants as u32);
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                11 => {
                    let id = u32_le(params, 0);
                    self.last_save_id = id;
                    let objective = params.len() > 4 && params[4] != 0;
                    let score = if params.len() >= 9 { f32_le(params, 5) } else { 0.0 };
                    let costume = if params.len() >= 25 { u32_le(params, 21) } else { 0 };
                    self.append_udp_log(&format!(
                        "ols savescore id={} objective={} score={} costume={}",
                        id, objective, score, costume
                    ));
                    let mut medal = 0u32;
                    if let Some(challenge) = self.ols_challenge_for_leaderboard_id(id, now) {
                        let identity = self.identity_for(session, client_key, identity_hint);
                        let player = self.player_for(&identity);
                        let mut entry = Entry {
                            player_id: identity.clone(),
                            name: player.name.clone(),
                            time_ms: 0,
                            distance: 0,
                            lums: 0,
                            deaths: 0,
                            restarts: 0,
                            completed: objective,
                            submitted_at: now,
                            attempts: 1,
                        };
                        if challenge.metric == "time" {
                            entry.time_ms = ((score as f64) * 1000.0).round().max(0.0) as i64;
                        } else if challenge.metric == "distance" {
                            entry.distance = (score.round() as i64).max(0);
                        } else if challenge.metric == "lums" {
                            entry.lums = (score.round() as i64).max(0);
                        }
                        let pid_key = identity.clone();
                        let scores = self.state.scores.entry(challenge.id.clone()).or_default();
                        let prev = scores.get(&pid_key).cloned();
                        if objective {
                            if better(&challenge, &entry, prev.as_ref()) {
                                entry.attempts = prev.as_ref().map(|p| p.attempts).unwrap_or(0) + 1;
                                scores.insert(pid_key.clone(), entry);
                            } else if let Some(p) = scores.get_mut(&pid_key) {
                                p.attempts = p.attempts.max(1) + 1;
                                p.name = player.name.clone();
                            }
                            self.save();
                            let ranked = rank_entries(&challenge, self.ranked_map(&challenge.id).as_ref());
                            let thresholds = medal_thresholds(&challenge, &ranked);
                            let score_value = if challenge.metric == "time" {
                                score.max(0.0)
                            } else {
                                score.round().max(0.0)
                            };
                            medal = medal_tier(&challenge.metric, score_value, &thresholds);
                        }
                    }
                    let w = RmcWriter::new().u8(1).u8(0).u32(medal).str("").str("");
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                12 => {
                    let id = u32_le(params, 0);
                    let score = f32_le(params, 4);
                    let identity = self.identity_for(session, client_key, identity_hint);
                    self.append_udp_log(&format!(
                        "ols savescoreinvasion id={} score={} identity={}",
                        id, score, identity
                    ));
                    if score.is_finite() {
                        let key = format!("{}:{}", identity, id);
                        let entry = self.state.invasion_scores.entry(key).or_insert(score);
                        if score > *entry {
                            *entry = score;
                        }
                        self.save();
                    }
                    return rmc_response(proto, call_id, method_id, &[]);
                }
                13 => {
                    let id_ghost = u64_le(params, 0);
                    let id_competition = u32_le(params, 8);
                    let id_costume = u32_le(params, 12);
                    let score = f32_le(params, 16);
                    let identity = self.identity_for(session, client_key, identity_hint);
                    self.append_udp_log(&format!(
                        "ols saveghost ghost={} competition={} costume={} score={} identity={}",
                        id_ghost, id_competition, id_costume, score, identity
                    ));
                    self.state.ghosts_saved.insert(id_ghost, SavedGhost { id_competition, id_costume, score });
                    self.save();
                    return rmc_response(proto, call_id, method_id, &[]);
                }
                17 => {
                    let identity = self.identity_for(session, client_key, identity_hint);
                    let count = (u32_le(params, 0) as usize).min(4096);
                    let mut levels = Vec::new();
                    for i in 0..count {
                        let off = 4 + i * 16;
                        if off + 16 > params.len() {
                            break;
                        }
                        levels.push(OlsLevel {
                            level_id: u32_le(params, off),
                            lums_count: u32_le(params, off + 4),
                            teensies_mask: u32_le(params, off + 8),
                            best_time: f32_le(params, off + 12),
                        });
                    }
                    self.append_udp_log(&format!(
                        "ols savelevelprogression identity={} levels={}",
                        identity, levels.len()
                    ));
                    self.state.levels.insert(identity, levels);
                    self.save();
                    return rmc_response(proto, call_id, method_id, &[]);
                }
                14 => {
                    let by_mode = self.ols_active_by_mode(now);
                    let identity = self.identity_for(session, client_key, identity_hint);
                    let mut w = RmcWriter::new().u32(4);
                    for position in 0..4 {
                        let Some(c) = &by_mode[position] else { continue };
                        let rem = ((c.end_at - now) as f64 / 1000.0).ceil().max(0.0) as u32;
                        let level_id = ols_level_id_for_challenge(c);
                        let (world, game_mode) = ols_world_mode(level_id);
                        let ranked = rank_entries(c, self.ranked_map(&c.id).as_ref());
                        let participants = (ranked.len() as u32).max(1);
                        let my_rank = ranked
                            .iter()
                            .position(|(_, e)| e.player_id == identity)
                            .map(|i| i as u32 + 1)
                            .unwrap_or(1);
                        let cid = ols_challenge_numeric_id(c) as u64;
                        let unit = match c.metric.as_str() {
                            "time" => 0u32,
                            "distance" => 1u32,
                            _ => 2u32,
                        };
                        let rows: Vec<_> = ranked.iter().take(5).collect();
                        w = w.u32(ols_challenge_numeric_id(c)).u32(participants).u32(0)
                            .u32(world).u32(game_mode).u32(my_rank).u32(rem).u32(rows.len() as u32);
                        for (rank, e) in rows {
                            let (pid, costume, country, play_level) = match self.state.players.get(&e.player_id) {
                                Some(p) => (
                                    p.pid,
                                    p.stats.costume,
                                    if p.country.is_empty() { country_id("PL") } else { country_id(&p.country) } as u32,
                                    p.stats.level.clamp(1, 255) as u32,
                                ),
                                None => (PRUDP_PID, 0, 0, 1),
                            };
                            let ghost_id = (cid << 32) | pid as u64;
                            w = w.u32(pid).str(&e.name).u64(ghost_id).u32(costume).u32(country)
                                .u32(play_level).u32(*rank as u32).f32(entry_score(c, e));
                        }
                        w = w.u32(unit);
                    }
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                15 => {
                    let identity = self.identity_for(session, client_key, identity_hint);
                    let mut past: Vec<Challenge> = self
                        .state
                        .challenges
                        .values()
                        .filter(|c| c.end_at <= now)
                        .cloned()
                        .collect();
                    past.sort_by(|a, b| b.end_at.cmp(&a.end_at).then(b.start_at.cmp(&a.start_at)));
                    let mut entries = Vec::new();
                    for c in past {
                        let ranked = rank_entries(&c, self.ranked_map(&c.id).as_ref());
                        let Some((idx, _)) = ranked.iter().find(|(_, e)| e.player_id == identity) else { continue };
                        // The game derives the history cup from rank percentiles
                        // (top 1% diamond, 10% gold, ...). With only a handful of
                        // demo players, rank 1/7 is 14% and drops to gold, so keep
                        // a minimum population until real players exceed it.
                        let max_rank = (ranked.len() as u32).max(1000);
                        let level_id = ols_level_id_for_challenge(&c);
                        let (world, mode) = ols_world_mode(level_id);
                        entries.push((
                            ols_challenge_numeric_id(&c),
                            c.title.clone(),
                            c.start_at,
                            c.end_at,
                            world,
                            mode,
                            *idx as u32 + 1,
                            max_rank,
                        ));
                    }
                    let begin = u32_le(params, 0) as usize;
                    let amount = u32_le(params, 4) as usize;
                    let total = entries.len();
                    let slice = if amount == 0 { &entries[begin.min(total)..] } else { &entries[begin.min(total)..(begin + amount).min(total)] };
                    let mut w = RmcWriter::new().u32(slice.len() as u32);
                    for (id, title, start_at, end_at, world, mode, rank, max_rank) in slice {
                        w = w.u32(*id).str(title);
                        w = Self::qdatetime(w, *start_at);
                        w = Self::qdatetime(w, *end_at);
                        w = w.u32(*world).u32(*mode).u32(*rank).u32(*max_rank);
                    }
                    w = w.u32(total as u32);
                    return rmc_response(proto, call_id, method_id, &w.out());
                }
                16 => {
                    let position = (u32_le(params, 0) as usize) % 4;
                    let by_mode = self.ols_active_by_mode(now);
                    let challenge = by_mode[position].clone();
                    if let Some(c) = challenge {
                        let rem = ((c.end_at - now) as f64 / 1000.0).ceil().max(0.0) as u32;
                        let id = ols_challenge_numeric_id(&c);
                        let level_id = ols_level_id_for_challenge(&c);
                        let (world, game_mode) = ols_world_mode(level_id);
                        let (goal, limit) = ols_level_config(level_id);
                        let seed = id.wrapping_mul(2654435761) & 0x7fffffff;
                        let identity = self.identity_for(session, client_key, identity_hint);
                        let ranked = rank_entries(&c, self.ranked_map(&c.id).as_ref());
                        let thresholds = medal_thresholds(&c, &ranked);
                        let best = ranked.iter().find(|(_, e)| e.player_id == identity).map(|(_, e)| {
                            if c.metric == "time" { e.time_ms as f32 / 1000.0 } else { metric_value(e, &c.metric) as f32 }
                        }).unwrap_or(0.0);
                        let w = RmcWriter::new()
                            .u32(id).str(&c.title);
                        let w = Self::qdatetime(w, c.start_at);
                        let w = Self::qdatetime(w, c.end_at);
                        let total_players = (ranked.len() as u32).max(1);
                        let my_rank = ranked
                            .iter()
                            .position(|(_, e)| e.player_id == identity)
                            .map(|i| i as u32 + 1)
                            .unwrap_or(1);
                        let w = w.u32(world).u32(game_mode)
                            .u32(my_rank).u32(total_players).str("").u32(seed)
                            .f32(goal).f32(limit).u64(id as u64).f32(best)
                            .f32(thresholds[0]).f32(thresholds[1]).f32(thresholds[2]).f32(thresholds[3])
                            .u32(rem);
                        let mut rows = RmcWriter::new().u32(ranked.len() as u32);
                        for (rank, e) in &ranked {
                            let v = entry_score(&c, e);
                            let (row_pid, costume, country) = match self.state.players.get(&e.player_id) {
                                Some(p) => (
                                    p.pid,
                                    p.stats.costume,
                                    if p.country.is_empty() { country_id("PL") } else { country_id(&p.country) } as u32,
                                ),
                                None => (PRUDP_PID, 0, 0),
                            };
                            let _ = costume;
                            rows = rows.u32(row_pid).str(&e.name).f32(v).u32(*rank as u32).u32(2489104255u32).u32(0).u32(country);
                        }
                        let w = w.bytes(&rows.out());
                        return rmc_response(proto, call_id, method_id, &w.out());
                    }
                    return rmc_response(proto, call_id, method_id, &[]);
                }
                _ => {}
            }
        }
        rmc_error(proto, call_id, 0x80010001)
    }

    fn prudp_reply_data(&mut self, pkt: &[u8], session: &mut Session, client_key: &str, identity_hint: Option<&str>) -> Option<Vec<u8>> {
        if pkt.len() < 15 {
            return None;
        }
        let flags = pkt[2] >> 3;
        let typ = pkt[2] & 7;
        if typ != 2 {
            return None;
        }
        let mut pos = 10usize;
        let _fragment = pkt[pos];
        pos += 1;
        let payload_len;
        if flags & 8 != 0 {
            if pos + 2 > pkt.len() {
                return None;
            }
            payload_len = u16::from_le_bytes([pkt[pos], pkt[pos + 1]]) as usize;
            pos += 2;
        } else {
            if pkt.len() < 4 + pos {
                return None;
            }
            payload_len = pkt.len() - 4 - pos;
        }
        if pos + payload_len > pkt.len() - 4 {
            return None;
        }
        let plain = prudp_rc4(PRUDP_CRYPTO_KEY, &pkt[pos..pos + payload_len]);
        if plain.is_empty() {
            return None;
        }
        let rmc: Vec<u8> = if plain[0] != 0 {
            let mut dec = ZlibDecoder::new(&plain[1..]).take((MAX_RMC + 1) as u64);
            let mut out = Vec::new();
            if dec.read_to_end(&mut out).is_err() || out.len() > MAX_RMC {
                return None;
            }
            out
        } else {
            plain[1..].to_vec()
        };
        if rmc.len() < 6 || (rmc[4] & 0x80) == 0 {
            return None;
        }
        let mut off = 4usize;
        let proto: u32;
        if rmc[off] == 0xff {
            if off + 3 > rmc.len() {
                return None;
            }
            proto = (rmc[off + 1] as u32) | ((rmc[off + 2] as u32) << 8);
            off += 3;
        } else {
            proto = (rmc[off] & 0x7f) as u32;
            off += 1;
        }
        if off + 8 > rmc.len() {
            return None;
        }
        let call_id = u32_le(&rmc, off);
        let method_id = u32_le(&rmc, off + 4);
        let params = if off + 8 <= rmc.len() { &rmc[off + 8..] } else { &rmc[0..0] };
        self.append_udp_log(&format!(
            "rmc proto={} call={} method={} params={}",
            proto, call_id, method_id, hex_preview(params, 256)
        ));
        let response = self.dispatch_rmc(proto, call_id, method_id, params, session, client_key, identity_hint);
        self.append_udp_log(&format!(
            "rmc-reply proto={} call={} method={} len={} data={}",
            proto, call_id, method_id, response.len(), hex_preview(&response, 512)
        ));
        let mut out_plain = Vec::with_capacity(1 + response.len());
        out_plain.push(0);
        out_plain.extend_from_slice(&response);
        let out_enc = prudp_rc4(PRUDP_CRYPTO_KEY, &out_plain);
        let mut header = vec![0u8; 13 + out_enc.len()];
        header[0] = pkt[1];
        header[1] = pkt[0];
        header[2] = 2 | ((2 | 4 | 8) << 3);
        header[3] = session.server_session;
        header[4..8].copy_from_slice(&session.client_sig.to_le_bytes());
        let seq = session.server_seq;
        session.server_seq = session.server_seq.wrapping_add(1);
        header[8..10].copy_from_slice(&seq.to_le_bytes());
        header[10] = 0;
        header[11..13].copy_from_slice(&(out_enc.len() as u16).to_le_bytes());
        header[13..].copy_from_slice(&out_enc);
        Some(prudp_append_checksum4(&header))
    }

    fn udp_packet(&mut self, data: &[u8], ip: &str, port: u16, identity_hint: Option<&str>) -> Vec<Vec<u8>> {
        if data.len() > MAX_UDP_BODY || !self.allow_rate(&format!("udp:{}", ip), now_ms(), 200.0, 400.0) {
            return Vec::new();
        }
        self.append_udp_log(&format!("{}:{} {}b {}", ip, port, data.len(), hex_preview(data, 256)));
        let client_key = if ip.is_empty() { "http" } else { ip };
        let mut replies = Vec::new();
        if data.len() >= 4 {
            let key = data[0];
            let typ = data[2] & 7;
            let flags = data[2] >> 3;
            let mut session = self.sessions.get(&key).cloned();
            if typ == 0 {
                if data.len() < 18 {
                    return replies;
                }
                let sig = match self.pending_syn.get(&key).copied() {
                    Some(s) => s,
                    None => {
                        let s = self.conn_sig;
                        self.conn_sig = self.conn_sig.wrapping_add(1);
                        self.pending_syn.insert(key, s);
                        s
                    }
                };
                let mut header = vec![0u8; 14];
                header[0] = data[1];
                header[1] = data[0];
                header[2] = 0x08;
                header[3] = data[3];
                header[4..10].copy_from_slice(&data[4..10]);
                header[10..14].copy_from_slice(&sig.to_le_bytes());
                replies.push(prudp_append_checksum4(&header));
            } else if typ == 1 {
                if data.len() < 18 {
                    return replies;
                }
                let server_sig = u32_le(data, 4);
                let client_sig = u32_le(data, 10);
                let sequence = u16::from_le_bytes([data[8], data[9]]);
                let inherited = identity_hint
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .or_else(|| self.identity_by_ip.get(client_key).cloned());
                if let Some(id) = &inherited {
                    self.remember_identity(client_key, id);
                }
                let s = Session {
                    server_sig,
                    client_sig,
                    client_session: data[3],
                    server_session: data[3],
                    server_seq: 1,
                    sequence,
                    identity: inherited,
                };
                self.sessions.insert(key, s);
                self.pending_syn.remove(&key);
                replies.push(prudp_ack(data, 1, data[3], client_sig, sequence));
            } else if typ == 4 {
                if let Some(s) = &session {
                    let seq = u16::from_le_bytes([data[8], data.get(9).copied().unwrap_or(0)]);
                    replies.push(prudp_ack(data, 4, s.server_session, s.client_sig, seq));
                }
            } else if typ == 3 && session.is_some() && (flags & 1) == 0 {
                let s = session.as_ref().unwrap();
                let seq = u16::from_le_bytes([data[8], data.get(9).copied().unwrap_or(0)]);
                replies.push(prudp_ack(data, 3, s.server_session, s.client_sig, seq));
            } else if typ == 2 && session.is_some() && (flags & 1) == 0 {
                let s = session.as_mut().unwrap();
                replies.push(prudp_data_ack(data, s));
                if let Some(reply) = self.prudp_reply_data(data, s, client_key, identity_hint) {
                    replies.push(reply);
                }
                self.sessions.insert(key, s.clone());
            }
        }
        for reply in &replies {
            self.append_udp_log(&format!("-> reply {}b {}", reply.len(), hex_preview(reply, 512)));
        }
        replies
    }
}

// ---- HTTP server ----------------------------------------------------------
fn parse_request(stream: &mut TcpStream) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > 128 * 1024 {
            return None;
        }
    }
    let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&buf[..head_end]);
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if headers.len() >= 128 {
                return None;
            }
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    if target.len() > 2048 {
        return None;
    }
    if headers.contains_key("transfer-encoding") {
        return None;
    }
    let mut body = buf[head_end + 4..].to_vec();
    if let Some(cl) = headers.get("content-length").and_then(|s| s.parse::<usize>().ok()) {
        if cl > MAX_REQUEST_BODY {
            return None;
        }
        while body.len() < cl {
            let n = stream.read(&mut tmp).ok()?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&tmp[..n]);
            if body.len() > MAX_REQUEST_BODY {
                return None;
            }
        }
        body.truncate(cl);
    }
    Some((method, target, headers, body))
}

fn send_response_type(stream: &mut TcpStream, status: u16, content_type: &str, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        401 => "Unauthorized",
        _ => "Internal Server Error",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        status,
        reason,
        content_type,
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn send_response(stream: &mut TcpStream, status: u16, body: &str) {
    send_response_type(stream, status, "application/json", body);
}

static ACTIVE_CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

struct ConnectionGuard;

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::Relaxed);
    }
}

fn split_target(target: &str) -> (String, HashMap<String, String>) {
    let target = if let Some((_, rest)) = target.split_once("://") {
        match rest.find('/') {
            Some(i) => &rest[i..],
            None => "/",
        }
    } else {
        target
    };
    let (path, query_s) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q),
        None => (target.to_string(), ""),
    };
    let mut query = HashMap::new();
    for pair in query_s.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let k = percent_decode(k).unwrap_or_else(|_| k.to_string());
        let v = percent_decode(v).unwrap_or_else(|_| v.to_string());
        query.insert(k, v);
    }
    (path, query)
}

fn handle_connection(mut stream: TcpStream, app: Arc<Mutex<AppState>>, config: Arc<ServerConfig>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let peer_ip = stream.peer_addr().map(|a| a.ip().to_string()).unwrap_or_else(|_| "unknown".to_string());
    let req = match parse_request(&mut stream) {
        Some(r) => r,
        None => {
            send_response(&mut stream, 400, "{\"error\":\"bad request\"}");
            return;
        }
    };
    let (method, target, headers, body) = req;
    let (path, query) = split_target(&target);
    let lower_path = path.to_ascii_lowercase();
    let mut state = match app.lock() {
        Ok(s) => s,
        Err(_) => {
            send_response(&mut stream, 500, "{\"error\":\"locked\"}");
            return;
        }
    };
    if !state.allow_rate(&format!("http:{}", peer_ip), now_ms(), 50.0, 100.0) {
        send_response(&mut stream, 429, "{\"error\":\"rate limited\"}");
        return;
    }
    if path == "/api/uplay/friends" {
        if method == "POST" && body.len() > 256 {
            send_response_type(&mut stream, 413, "text/plain", "body too large");
            return;
        }
        let identity = match api_actor(&headers, "") {
            Ok(id) => id,
            Err(_) => {
                send_response_type(&mut stream, 401, "text/plain", "missing token");
                return;
            }
        };
        state.append_request_log(&format!("uplay friends {} identity={}", method, short_id(&identity)));
        if method == "GET" {
            let body = state
                .state
                .players
                .get(&identity)
                .map(|p| state.friend_names_for(p).join("\n"))
                .unwrap_or_default();
            send_response_type(&mut stream, 200, "text/plain; charset=utf-8", &body);
            return;
        }
        if method == "POST" {
            let raw = String::from_utf8_lossy(&body);
            let Some(name) = clean_display_name(&raw) else {
                send_response_type(&mut stream, 400, "text/plain", "bad name");
                return;
            };
            state.player_for(&identity);
            let Some(fid) = state.resolve_player_target("", &name) else {
                send_response_type(&mut stream, 404, "text/plain", "unknown player");
                return;
            };
            if fid == identity {
                send_response_type(&mut stream, 400, "text/plain", "cannot friend self");
                return;
            }
            let status = state.request_friend(&identity, &fid);
            state.save();
            state.append_request_log(&format!(
                "uplay friend request identity={} name={} status={}",
                short_id(&identity), name, status
            ));
            send_response_type(&mut stream, 200, "text/plain", "OK");
            return;
        }
        send_response_type(&mut stream, 405, "text/plain", "method not allowed");
        return;
    }
    if path.starts_with("/api/ubistorage/") {
        let key = path.trim_start_matches("/api/ubistorage/").to_string();
        if !valid_ubistorage_key(&key) {
            send_response(&mut stream, 400, "{\"error\":\"bad storage key\"}");
            return;
        }
        if method != "GET" {
            if method != "POST" && method != "PUT" {
                send_response(&mut stream, 405, "{\"error\":\"method not allowed\"}");
                return;
            }
            if body.len() > MAX_GHOST_BODY {
                send_response(&mut stream, 413, "{\"error\":\"body too large\"}");
                return;
            }
            if !state.allow_rate(&format!("ghost:{}", peer_ip), now_ms(), 2.0, 10.0) {
                send_response(&mut stream, 429, "{\"error\":\"rate limited\"}");
                return;
            }
        }
        state.append_request_log(&format!(
            "{} {} headers={:?} body_len={} body_hex={}",
            method, path, redacted_headers(&headers), body.len(), hex_preview(&body, 256)
        ));
        if method != "GET" && !body.is_empty() {
            let dir = state.data_dir.join("ubistorage-bodies");
            let _ = fs::create_dir_all(&dir);
            let _ = fs::write(dir.join(format!("{}_{}.bin", now_ms(), key)), &body);
            // Keep the best ghost per challenge (and the uploader's per-pid
            // ghost) so a weaker run cannot replace the player's best ghost.
            let gdir = state.data_dir.join("ghosts");
            let _ = fs::create_dir_all(&gdir);
            if let Some((ty, cid)) = key.split_once('_') {
                if ty == "80000001" {
                    if let Ok(cid_num) = u64::from_str_radix(cid, 16) {
                        let new_score = if body.len() >= 0x5c {
                            Some(f32::from_be_bytes([body[0x58], body[0x59], body[0x5a], body[0x5b]]))
                        } else { None };
                        let best_file = gdir.join(format!("{}.ghost", cid));
                        let old_score = fs::read(&best_file).ok().and_then(|d| {
                            if d.len() >= 0x5c {
                                Some(f32::from_be_bytes([d[0x58], d[0x59], d[0x5a], d[0x5b]]))
                            } else { None }
                        });
                        let is_time = state.state.challenges.values()
                            .find(|c| ols_challenge_numeric_id(c) == cid_num as u32)
                            .map(|c| c.metric == "time").unwrap_or(false);
                        let better = match (new_score, old_score) {
                            (Some(n), Some(o)) => if is_time { n <= o } else { n >= o },
                            (Some(_), None) | (None, None) => true,
                            (None, Some(_)) => false,
                        };
                        if better {
                            let _ = fs::write(&best_file, &body);
                            let pid = headers.get("x-player-token").and_then(|t| state.state.players.get(t.trim())).map(|p| p.pid);
                            if let Some(pid) = pid {
                                let _ = fs::write(gdir.join(format!("{:x}_{:x}.ghost", cid_num as u32, pid)), &body);
                            }
                        }
                    }
                } else {
                    let _ = fs::write(gdir.join(format!("{}.ghost", cid)), &body);
                }
            }
        }
        if method != "GET" {
            send_response(&mut stream, 200, "{\"ok\":true}");
            return;
        }
    }
    let is_login = lower_path.ends_with("/ubiaccountservice.svc/rest/loginandget");
    if is_login {
        let user = serde_json::from_slice::<Value>(&body).ok()
            .and_then(|v| v.get("userName").and_then(|u| u.as_str()).map(|s| short_id(s)))
            .unwrap_or_default();
        state.append_request_log(&format!("{} {} LOGINANDGET user={} body_len={}", method, path, user, body.len()));
        let token: Vec<u8> = b"testtoken".to_vec();
        let body_json = serde_json::to_string(&json!({"LogInAndGetResult": {"Token": token}})).unwrap_or_default();
        send_response(&mut stream, 200, &body_json);
        return;
    }
    if path == "/OnlineConfigService.svc/GetOnlineConfig" && method == "GET" {
        state.append_request_log(&format!("{} {}", method, target));
        let sandbox_host = &config.public_host;
        let sandbox = format!("prudps:/address={};port={}", sandbox_host, config.udp_port);
        let body_json = serde_json::to_string(&json!([
            {"Name": "SandboxUrl", "Values": [sandbox]},
            {"Name": "SandboxUrlWS", "Values": [format!("{}:{}", sandbox_host, config.udp_port + 1)]},
            {"Name": "TrackingSandboxURL", "Values": [sandbox]},
            {"Name": "TrackingSandboxUrl", "Values": [sandbox]},
        ])).unwrap_or_default();
        send_response(&mut stream, 200, &body_json);
        return;
    }
    if path.starts_with("/api/ubistorage/") && method == "GET" {
        let bytes = vec![0u8; 4096];
        let key = path.trim_start_matches("/api/ubistorage/");
        if let Some(rest) = key.strip_prefix("80000002_") {
            if let Ok(cid) = u64::from_str_radix(rest, 16) {
                let file = state.data_dir.join("ghosts").join(format!("{:x}.ghost", cid));
                if let Ok(mut data) = fs::read(&file) {
                    if data.len() >= 84 {
                        let seed = ((cid as u32).wrapping_mul(2654435761)) & 0x7fffffff;
                        data[80..84].copy_from_slice(&seed.to_be_bytes());
                    }
                    state.append_request_log(&format!("GET {} ghost {} bytes", path, data.len()));
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len());
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&data);
                    let _ = stream.flush();
                    return;
                }
            }
        }
        if let Some(rest) = key.strip_prefix("80000001_") {
            let mut found = None;
            if rest.len() >= 8 {
                let (cid_hex, pid_hex) = rest.split_at(rest.len() - 8);
                if let (Ok(cid), Ok(pid)) = (u32::from_str_radix(cid_hex, 16), u32::from_str_radix(pid_hex, 16)) {
                    let gdir = state.data_dir.join("ghosts");
                    for name in [format!("{:x}_{:x}.ghost", cid, pid), format!("{:x}.ghost", cid)] {
                        if let Ok(mut data) = fs::read(gdir.join(name)) {
                            if data.len() >= 84 {
                                let seed = (cid.wrapping_mul(2654435761)) & 0x7fffffff;
                                data[80..84].copy_from_slice(&seed.to_be_bytes());
                            }
                            found = Some(data);
                            break;
                        }
                    }
                }
            } else if let Ok(cid) = u32::from_str_radix(rest, 16) {
                if let Ok(mut data) = fs::read(state.data_dir.join("ghosts").join(format!("{:x}.ghost", cid))) {
                    if data.len() >= 84 {
                        let seed = (cid.wrapping_mul(2654435761)) & 0x7fffffff;
                        data[80..84].copy_from_slice(&seed.to_be_bytes());
                    }
                    found = Some(data);
                }
            }
            if let Some(data) = found {
                state.append_request_log(&format!("GET {} ghost {} bytes", path, data.len()));
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len());
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&data);
                let _ = stream.flush();
                return;
            }
        }
        state.append_request_log(&format!("GET {} placeholder {} bytes", path, bytes.len()));
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len());
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&bytes);
        let _ = stream.flush();
        return;
    }
    if path == "/api/udp" && method == "POST" {
        if body.len() > MAX_UDP_BODY {
            send_response(&mut stream, 413, "{\"error\":\"body too large\"}");
            return;
        }
        let token_hint = headers.get("x-player-token").map(|s| s.trim()).filter(|s| valid_player_id(s));
        let loopback_peer = peer_ip == "127.0.0.1" || peer_ip == "::1";
        let client_ip = headers.get("x-client-ip")
            .filter(|s| loopback_peer && s.parse::<IpAddr>().is_ok())
            .cloned()
            .unwrap_or_else(|| peer_ip.clone());
        let replies = state.udp_packet(&body, &client_ip, config.udp_port, token_hint);
        let encoded: Vec<String> = replies.iter().map(|r| base64_encode(r)).collect();
        let body_json = serde_json::to_string(&json!({"replies": encoded})).unwrap_or_default();
        send_response(&mut stream, 200, &body_json);
        return;
    }
    if path == "/api" || path.starts_with("/api/") {
        state.append_request_log(&format!("{} {}", method, path));
        if method == "POST" && body.len() > MAX_BODY {
            send_response(&mut stream, 413, "{\"error\":\"body too large\"}");
            return;
        }
        let (status, value) = state.api(&method, &path, &query, &headers, &body);
        let body_json = serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string());
        send_response(&mut stream, status, &body_json);
        return;
    }
    if path == "/" && method == "GET" {
        let body_json = serde_json::to_string(&json!({
            "service": "rayman-legends-online",
            "endpoints": ["/api/health", "/api/challenges", "/api/archives", "/api/leaderboard", "/api/score", "/api/player/:id"],
        })).unwrap_or_default();
        send_response(&mut stream, 200, &body_json);
        return;
    }
    send_response(&mut stream, 404, "{\"error\":\"not found\"}");
}

struct ServerConfig {
    public_host: String,
    udp_port: u16,
}

struct CliOpts {
    host: String,
    port: u16,
    udp_host: String,
    udp_port: u16,
    public_host: String,
    data_dir: PathBuf,
    challenges_file: Option<PathBuf>,
    admin_token: Option<String>,
    seed: String,
    help: bool,
}

fn parse_cli(argv: &[String]) -> Result<CliOpts, String> {
    let mut opts = CliOpts {
        host: "127.0.0.1".to_string(),
        port: 8090,
        udp_host: "127.0.0.1".to_string(),
        udp_port: 21030,
        public_host: "127.0.0.1".to_string(),
        data_dir: env::current_dir().map(|p| p.join(".wwt-online")).unwrap_or_else(|_| PathBuf::from(".wwt-online")),
        challenges_file: None,
        admin_token: env::var("ONLINE_ADMIN_TOKEN").ok(),
        seed: env::var("ONLINE_SEED").unwrap_or_default(),
        help: false,
    };
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        let val = |i: &mut usize| -> Result<String, String> {
            *i += 1;
            argv.get(*i).cloned().ok_or_else(|| format!("missing value for {}", a))
        };
        match a {
            "--port" => opts.port = val(&mut i)?.parse().map_err(|_| "bad --port".to_string())?,
            "--host" => opts.host = val(&mut i)?,
            "--udp-port" => opts.udp_port = val(&mut i)?.parse().map_err(|_| "bad --udp-port".to_string())?,
            "--udp-host" => opts.udp_host = val(&mut i)?,
            "--public-host" => opts.public_host = val(&mut i)?,
            "--data" => opts.data_dir = PathBuf::from(val(&mut i)?),
            "--challenges" => opts.challenges_file = Some(PathBuf::from(val(&mut i)?)),
            "--admin-token" => opts.admin_token = Some(val(&mut i)?),
            "--seed" => opts.seed = val(&mut i)?,
            "-h" | "--help" => opts.help = true,
            other => return Err(format!("unknown option: {}", other)),
        }
        i += 1;
    }
    Ok(opts)
}

fn main() {
    let argv: Vec<String> = env::args().skip(1).collect();
    let opts = match parse_cli(&argv) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(2);
        }
    };
    if opts.help {
        println!("Usage: rayman-online-server [options]
  --port N           HTTP listen port (default 8090; use 80 for Windows game client)
  --host ADDR        HTTP bind address (default 127.0.0.1; keep private)
  --udp-port N       PRUDP UDP listen port (default 21030)
  --udp-host ADDR    UDP bind address (default 127.0.0.1)
  --public-host ADDR host to advertise in OnlineConfig SandboxUrl (default 127.0.0.1)
  --data DIR         leaderboard data directory (default ./.wwt-online)
  --challenges FILE  challenge pool JSON (array or {{pool, expertPool}})
  --seed TEXT        rotation seed (default env ONLINE_SEED or empty)
  --admin-token T    enable admin endpoints with header x-admin-token: T");
        return;
    }
    let pool_value = match &opts.challenges_file {
        Some(file) => match fs::read_to_string(file).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
            Some(v) => v,
            None => {
                eprintln!("bad challenges file");
                std::process::exit(2);
            }
        },
        None => Value::Null,
    };
    let cfg = match normalize_config(&pool_value) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(2);
        }
    };
    let mut loaded_app = match AppState::load(cfg, opts.seed.clone(), opts.admin_token.clone(), opts.data_dir.clone()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("cannot open data dir: {}", e);
            std::process::exit(1);
        }
    };
    loaded_app.purge_demo_players();
    loaded_app.set_public(opts.public_host.clone(), opts.udp_port);
    let app = Arc::new(Mutex::new(loaded_app));
    let server_config = Arc::new(ServerConfig { public_host: opts.public_host.clone(), udp_port: opts.udp_port });
    let udp_socket = match UdpSocket::bind((opts.udp_host.as_str(), opts.udp_port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cannot bind UDP {}:{}: {}", opts.udp_host, opts.udp_port, e);
            std::process::exit(1);
        }
    };
    let udp_app = Arc::clone(&app);
    thread::spawn(move || {
        let mut buf = [0u8; 65535];
        loop {
            match udp_socket.recv_from(&mut buf) {
                Ok((n, src)) => {
                    let replies = {
                        let mut state = match udp_app.lock() {
                            Ok(s) => s,
                            Err(_) => continue,
                        };
                        state.udp_packet(&buf[..n], &src.ip().to_string(), src.port(), None)
                    };
                    for reply in replies {
                        let _ = udp_socket.send_to(&reply, src);
                    }
                }
                Err(_) => continue,
            }
        }
    });
    let listener = match TcpListener::bind((opts.host.as_str(), opts.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot bind HTTP {}:{}: {}", opts.host, opts.port, e);
            std::process::exit(1);
        }
    };
    println!("online server on http://{}:{}/api/ (udp {}, data {})", opts.host, opts.port, opts.udp_port, app.lock().map(|s| s.data_file.display().to_string()).unwrap_or_default());
    if opts.admin_token.is_some() {
        println!("admin endpoints enabled");
    }
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if ACTIVE_CONNECTIONS.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
                    ACTIVE_CONNECTIONS.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let app = Arc::clone(&app);
                let cfg = Arc::clone(&server_config);
                thread::spawn(move || {
                    let _guard = ConnectionGuard;
                    handle_connection(stream, app, cfg);
                });
            }
            Err(_) => continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_matches_js_dates() {
        let cfg = normalize_config(&Value::Null).unwrap();
        // 2026-12-24T18:00:00Z
        let now = 1798135200000i64;
        assert_eq!(period_key_for(now, "daily"), "2026-12-24");
        assert_eq!(period_key_for(now, "weekly"), "2026-W52");
        let list = active_challenges(now, &cfg, "");
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].id, "2026-12-24-daily-normal");
        assert_eq!(list[2].id, "2026-W52-weekly-normal");
        let lvl = ols_level_id_for_challenge(&list[0]);
        assert!(lvl < 44);
        let (world, game_mode) = ols_world_mode(lvl);
        assert_ne!(world, 0);
        assert!(game_mode <= 5);
        assert_eq!(ols_mode_for_challenge(&list[0]), 0);
    }

    #[test]
    fn ols_leaderboard_returns_real_rows() {
        let tmp = std::env::temp_dir().join(format!("rl-rust-test-{}", now_ms()));
        let cfg = normalize_config(&Value::Null).unwrap();
        let mut app = AppState::load(cfg, String::new(), None, tmp.clone()).unwrap();
        let now = now_ms();
        let challenge = active_challenges(now, &app.cfg, &app.seed)[0].clone();
        app.state.scores.entry(challenge.id.clone()).or_default().insert(
            "test1".to_string(),
            Entry {
                player_id: "test1".to_string(),
                name: "Player".to_string(),
                time_ms: 45123,
                distance: 0,
                lums: 0,
                deaths: 0,
                restarts: 0,
                completed: true,
                submitted_at: now,
                attempts: 1,
            },
        );
        let id = if challenge.id.contains("-daily-normal") { 0xbb123f66 } else { ols_challenge_numeric_id(&challenge) };
        let mut params = Vec::new();
        params.extend_from_slice(&id.to_le_bytes());
        let mut session = Session {
            server_sig: 0,
            client_sig: 0,
            client_session: 0,
            server_session: 0,
            server_seq: 1,
            sequence: 0,
            identity: Some("test1".to_string()),
        };
        let resp = app.dispatch_rmc(200, 33, 9, &params, &mut session, "test", None);
        assert!(!resp.is_empty());
        // Login/SaveLocale identity + name flow.
        let mut login = Vec::new();
        for s in ["Tracking", "0123456789abcdef0123456789abcdef"] {
            login.extend_from_slice(&((s.len() as u16 + 1).to_le_bytes()));
            login.extend_from_slice(s.as_bytes());
            login.push(0);
        }
        let resp = app.dispatch_rmc(16, 7, 4, &login, &mut session, "10.0.0.2", None);
        assert!(!resp.is_empty());
        assert_eq!(session.identity.as_deref(), Some("0123456789abcdef0123456789abcdef"));
        let mut locale = Vec::new();
        for s in ["en-US", "Alice"] {
            locale.extend_from_slice(&((s.len() as u16 + 1).to_le_bytes()));
            locale.extend_from_slice(s.as_bytes());
            locale.push(0);
        }
        let resp = app.dispatch_rmc(200, 22, 2, &locale, &mut session, "10.0.0.2", None);
        assert!(!resp.is_empty());
        let player = app.state.players.get("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(player.name, "Alice");
        assert!(player.pid >= 1000);
        // Windows suffix token: "#abcdef12" becomes identity, clean name stays.
        let mut locale2 = Vec::new();
        for s in ["en-US", "Alice#deadbeef"] {
            locale2.extend_from_slice(&((s.len() as u16 + 1).to_le_bytes()));
            locale2.extend_from_slice(s.as_bytes());
            locale2.push(0);
        }
        app.dispatch_rmc(200, 23, 2, &locale2, &mut session, "10.0.0.3", None);
        let p2 = app.state.players.get("deadbeef").unwrap();
        assert_eq!(p2.name, "Alice");
        assert_ne!(p2.pid, app.state.players.get("0123456789abcdef0123456789abcdef").unwrap().pid);
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn rename_updates_players_and_leaderboard_entries() {
        let tmp = std::env::temp_dir().join(format!("rl-rust-rename-{}", now_ms()));
        let cfg = normalize_config(&Value::Null).unwrap();
        let mut app = AppState::load(cfg, String::new(), None, tmp.clone()).unwrap();
        let now = now_ms();
        let challenge = active_challenges(now, &app.cfg, &app.seed)[0].clone();
        let id = app.player_for("player-1");
        app.state.scores.entry(challenge.id.clone()).or_default().insert(
            "player-1".to_string(),
            Entry {
                player_id: "player-1".to_string(),
                name: id.name.clone(),
                time_ms: 1000,
                distance: 10,
                lums: 0,
                deaths: 0,
                restarts: 0,
                completed: true,
                submitted_at: now,
                attempts: 1,
            },
        );
        assert!(app.rename_player("player-1", "  New Name  "));
        assert_eq!(app.state.players.get("player-1").unwrap().name, "New Name");
        assert_eq!(app.state.scores[&challenge.id]["player-1"].name, "New Name");
        assert!(!app.rename_player("player-1", "bad\nname"));
        // Browser SaveLocale keeps the UUID identity even when the display has #hex.
        let mut locale = Vec::new();
        for s in ["en-US", "Bob#deadbeef"] {
            locale.extend_from_slice(&((s.len() as u16 + 1).to_le_bytes()));
            locale.extend_from_slice(s.as_bytes());
            locale.push(0);
        }
        let mut session = Session {
            server_sig: 0, client_sig: 0, client_session: 0, server_session: 0, server_seq: 1, sequence: 0,
            identity: Some("player-1".to_string()),
        };
        let hint = Some("player-1");
        app.dispatch_rmc(200, 24, 2, &locale, &mut session, "http", hint);
        assert_eq!(app.state.players.get("player-1").unwrap().name, "Bob#deadbeef");
        assert_eq!(app.state.scores[&challenge.id]["player-1"].name, "Bob#deadbeef");
        assert!(!app.state.players.contains_key("deadbeef"));
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn profile_friends_and_filtered_leaderboard() {
        let tmp = std::env::temp_dir().join(format!("rl-rust-profile-{}", now_ms()));
        let cfg = normalize_config(&Value::Null).unwrap();
        let mut app = AppState::load(cfg, String::new(), None, tmp.clone()).unwrap();
        let now = now_ms();
        let challenge = active_challenges(now, &app.cfg, &app.seed)[0].clone();
        let headers = HashMap::new();
        let empty_query = HashMap::new();
        let auth = |id: &str| HashMap::from([("x-player-token".to_string(), id.to_string())]);

        let claim = |app: &mut AppState, body: Value| {
            let id = body["playerId"].as_str().unwrap_or("").to_string();
            let bytes = serde_json::to_vec(&body).unwrap();
            app.api("POST", "/api/claim", &empty_query, &auth(&id), &bytes)
        };
        let (status, value) = claim(&mut app, json!({"playerId": "alice", "name": "Alice", "country": "de"}));
        assert_eq!(status, 200);
        assert_eq!(value["name"], "Alice");
        assert_eq!(value["country"], "DE");
        let (status, value) = claim(&mut app, json!({"playerId": "alice", "country": "fr", "setCountry": true}));
        assert_eq!(status, 200);
        assert_eq!(value["country"], "FR");
        assert_eq!(value["countryId"], 76);
        let (status, value) = claim(&mut app, json!({"playerId": "alice", "country": "de"}));
        assert_eq!(status, 200);
        assert_eq!(value["country"], "FR");
        let (status, value) = claim(&mut app, json!({"playerId": "alice", "country": "!!", "setCountry": true}));
        assert_eq!(status, 200);
        assert_eq!(value["country"], "FR");
        assert_eq!(app.state.players["alice"].name, "Alice");
        claim(&mut app, json!({"playerId": "bob", "name": "Bob", "country": "DE"}));
        claim(&mut app, json!({"playerId": "carol", "name": "Carol", "country": "fr"}));

        let profile_query = HashMap::from([("playerId".to_string(), "alice".to_string())]);
        let (status, value) = app.api("GET", "/api/profile", &profile_query, &headers, &[]);
        assert_eq!(status, 200);
        assert_eq!(value["country"], "FR");
        assert_eq!(value["friends"], json!([]));
        let missing = HashMap::from([("playerId".to_string(), "nobody".to_string())]);
        assert_eq!(app.api("GET", "/api/profile", &missing, &headers, &[]).0, 404);
        let bad_id = HashMap::from([("playerId".to_string(), "bad id!".to_string())]);
        assert_eq!(app.api("GET", "/api/profile", &bad_id, &headers, &[]).0, 400);

        let friends = |app: &mut AppState, body: Value| {
            let id = body["playerId"].as_str().unwrap_or("").to_string();
            let bytes = serde_json::to_vec(&body).unwrap();
            app.api("POST", "/api/friends", &empty_query, &auth(&id), &bytes)
        };
        // Mutating routes require the injected token and reject a mismatched actor.
        let bytes = serde_json::to_vec(&json!({"playerId": "alice", "action": "add", "friendId": "carol"})).unwrap();
        let (status, _) = app.api("POST", "/api/friends", &empty_query, &headers, &bytes);
        assert_eq!(status, 401);
        let bytes = serde_json::to_vec(&json!({"playerId": "bob", "action": "add", "friendId": "carol"})).unwrap();
        assert_eq!(app.api("POST", "/api/friends", &empty_query, &auth("alice"), &bytes).0, 403);
        let (status, value) = friends(&mut app, json!({"playerId": "alice", "action": "add", "friendId": "bob"}));
        assert_eq!(status, 200);
        assert_eq!(value["status"], "request_sent");
        assert_eq!(value["friends"], json!([]));
        let bob_q = HashMap::from([("playerId".to_string(), "bob".to_string())]);
        let (_, bob_profile) = app.api("GET", "/api/profile", &bob_q, &headers, &[]);
        assert_eq!(bob_profile["requests"], json!([{"playerId": "alice", "name": "Alice"}]));
        // Rejecting a request leaves both sides un-friended.
        let (_, value) = friends(&mut app, json!({"playerId": "carol", "action": "add", "friendId": "alice"}));
        assert_eq!(value["status"], "request_sent");
        let (_, value) = friends(&mut app, json!({"playerId": "alice", "action": "reject", "friendId": "carol"}));
        assert_eq!(value["status"], "rejected");
        assert_eq!(value["friends"], json!([]));
        assert_eq!(friends(&mut app, json!({"playerId": "alice", "action": "accept", "friendId": "carol"})).0, 400);
        // Accepting Bob's request makes the friendship mutual.
        let (status, value) = friends(&mut app, json!({"playerId": "bob", "action": "accept", "friendId": "alice"}));
        assert_eq!(status, 200);
        assert_eq!(value["status"], "accepted");
        assert_eq!(value["friends"], json!(["alice"]));
        let (_, value) = friends(&mut app, json!({"playerId": "alice", "action": "add", "friendId": "bob"}));
        assert_eq!(value["status"], "already_friends");
        assert_eq!(value["friends"], json!(["bob"]));
        assert_eq!(friends(&mut app, json!({"playerId": "alice", "action": "add", "friendId": "alice"})).0, 400);
        assert_eq!(friends(&mut app, json!({"playerId": "alice", "action": "nope", "friendId": "carol"})).0, 400);

        let score = |app: &mut AppState, pid: &str, name: &str, v: i64| {
            app.state.scores.entry(challenge.id.clone()).or_default().insert(
                pid.to_string(),
                Entry {
                    player_id: pid.to_string(),
                    name: name.to_string(),
                    time_ms: v,
                    distance: v,
                    lums: v,
                    deaths: 0,
                    restarts: 0,
                    completed: true,
                    submitted_at: now + v,
                    attempts: 1,
                },
            );
        };
        score(&mut app, "alice", "Alice", 1000);
        score(&mut app, "bob", "Bob", 2000);
        score(&mut app, "carol", "Carol", 3000);

        let lb = |app: &mut AppState, params: &[(&str, &str)]| {
            let q: HashMap<String, String> = params.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            app.api("GET", "/api/leaderboard", &q, &headers, &[])
        };
        let (status, value) = lb(&mut app, &[("challenge", &challenge.id), ("scope", "friends"), ("player", "alice")]);
        assert_eq!(status, 200);
        assert_eq!(value["total"], 2);
        let ids: Vec<&str> = value["entries"].as_array().unwrap().iter().map(|e| e["playerId"].as_str().unwrap()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"alice") && ids.contains(&"bob"));
        assert_eq!(value["entries"][0]["rank"], 1);
        assert_eq!(value["entries"][1]["rank"], 2);
        let alice_entry = value["entries"].as_array().unwrap().iter().find(|e| e["playerId"] == "alice").unwrap();
        assert_eq!(alice_entry["country"], "FR");
        assert_eq!(value["me"]["country"], "FR");
        assert!(value["me"].is_object());

        let (status, value) = lb(&mut app, &[("challenge", &challenge.id), ("scope", "country"), ("country", "fr")]);
        assert_eq!(status, 200);
        assert_eq!(value["total"], 2);
        let ids: Vec<&str> = value["entries"].as_array().unwrap().iter().map(|e| e["playerId"].as_str().unwrap()).collect();
        assert!(ids.contains(&"alice") && ids.contains(&"carol"));
        // Omitted country + player falls back to that player's stored country.
        let (_, value) = lb(&mut app, &[("challenge", &challenge.id), ("scope", "country"), ("player", "carol")]);
        let ids: Vec<&str> = value["entries"].as_array().unwrap().iter().map(|e| e["playerId"].as_str().unwrap()).collect();
        assert!(ids.contains(&"alice") && ids.contains(&"carol"));
        assert_eq!(ids.len(), 2);
        // Pagination and rank renumbering after filtering.
        let (_, value) = lb(&mut app, &[("challenge", &challenge.id), ("scope", "country"), ("country", "FR"), ("offset", "1"), ("limit", "1")]);
        assert_eq!(value["total"], 2);
        assert_eq!(value["offset"], 1);
        assert_eq!(value["entries"].as_array().unwrap().len(), 1);
        assert_eq!(value["entries"][0]["rank"], 2);
        // Global default remains unfiltered.
        let (_, value) = lb(&mut app, &[("challenge", &challenge.id)]);
        assert_eq!(value["total"], 3);

        let (status, value) = friends(&mut app, json!({"playerId": "alice", "action": "remove", "friendId": "bob"}));
        assert_eq!(status, 200);
        assert_eq!(value["friends"], json!([]));
        let (_, value) = lb(&mut app, &[("challenge", &challenge.id), ("scope", "friends"), ("player", "alice")]);
        assert_eq!(value["total"], 1);
        assert_eq!(value["entries"][0]["playerId"], "alice");
        let (_, value) = app.api("GET", "/api/profile", &profile_query, &headers, &[]);
        assert_eq!(value["friends"], json!([]));

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn stats_and_friend_by_name() {
        let tmp = std::env::temp_dir().join(format!("rl-rust-statsapi-{}", now_ms()));
        let cfg = normalize_config(&Value::Null).unwrap();
        let mut app = AppState::load(cfg, String::new(), None, tmp.clone()).unwrap();
        let headers = HashMap::new();
        let empty_query = HashMap::new();
        let post = |app: &mut AppState, path: &str, body: Value| {
            let id = body["playerId"].as_str().unwrap_or("").to_string();
            let auth = HashMap::from([("x-player-token".to_string(), id)]);
            let bytes = serde_json::to_vec(&body).unwrap();
            app.api("POST", path, &empty_query, &auth, &bytes)
        };
        post(&mut app, "/api/claim", json!({"playerId": "alice", "name": "Alice", "country": "PL"}));
        post(&mut app, "/api/claim", json!({"playerId": "bob", "name": "Bob", "country": "DE"}));
        let (status, value) = post(&mut app, "/api/stats", json!({"playerId": "alice", "distance": 123.4, "lums": 50, "deaths": 2, "jumps": 4, "kills": 7}));
        assert_eq!(status, 200);
        assert_eq!(value["stats"]["run_distance"], 123);
        assert_eq!(value["stats"]["jumps"], 4);
        let q = HashMap::from([("playerId".to_string(), "alice".to_string())]);
        let (_, profile) = app.api("GET", "/api/profile", &q, &headers, &[]);
        assert_eq!(profile["stats"]["kills"], 7);
        assert_eq!(profile["countryId"], 177);
        let (status, value) = post(&mut app, "/api/friends", json!({"playerId": "alice", "action": "add", "friendName": "Bob"}));
        assert_eq!(status, 200);
        assert_eq!(value["friendId"], "bob");
        assert_eq!(value["status"], "request_sent");
        assert_eq!(value["friendNames"], json!([]));
        let (status, value) = post(&mut app, "/api/friends", json!({"playerId": "bob", "action": "accept", "friendId": "alice"}));
        assert_eq!(status, 200);
        assert_eq!(value["status"], "accepted");
        let (_, profile) = app.api("GET", "/api/profile", &q, &headers, &[]);
        assert_eq!(profile["friendNames"], json!(["Bob"]));
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn remaining_ols_methods_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("rl-rust-ols-all-{}", now_ms()));
        let cfg = normalize_config(&Value::Null).unwrap();
        let mut app = AppState::load(cfg, String::new(), None, tmp.clone()).unwrap();
        let mut p = app.player_for("alice");
        p.name = "Alice".to_string();
        p.country = "PL".to_string();
        let pid = p.pid;
        app.state.players.insert("alice".to_string(), p);
        let mut session = Session {
            server_sig: 0,
            client_sig: 0,
            client_session: 0,
            server_session: 0,
            server_seq: 1,
            sequence: 0,
            identity: Some("alice".to_string()),
        };
        let hint = Some("alice");
        let call = |app: &mut AppState, session: &mut Session, method: u32, params: &[u8]| {
            app.dispatch_rmc(200, 1, method, params, session, "http", hint)
        };

        // 17 SaveLevelProgression
        let mut params = 2u32.to_le_bytes().to_vec();
        for (id, lums, mask, time) in [(10u32, 50u32, 7u32, 12.5f32), (11, 60, 15, 9.25)] {
            params.extend_from_slice(&id.to_le_bytes());
            params.extend_from_slice(&lums.to_le_bytes());
            params.extend_from_slice(&mask.to_le_bytes());
            params.extend_from_slice(&time.to_le_bytes());
        }
        call(&mut app, &mut session, 17, &params);
        assert_eq!(app.state.levels["alice"].len(), 2);
        assert_eq!(app.state.levels["alice"][1].level_id, 11);

        // 12 SaveScoreInvasion
        let mut params = 0x1234u32.to_le_bytes().to_vec();
        params.extend_from_slice(&99.5f32.to_le_bytes());
        call(&mut app, &mut session, 12, &params);
        assert_eq!(app.state.invasion_scores["alice:4660"], 99.5);

        // 13 SaveGhost
        let mut params = 0xabcu64.to_le_bytes().to_vec();
        params.extend_from_slice(&77u32.to_le_bytes());
        params.extend_from_slice(&5u32.to_le_bytes());
        params.extend_from_slice(&12.5f32.to_le_bytes());
        call(&mut app, &mut session, 13, &params);
        let g = &app.state.ghosts_saved[&0xabc];
        assert_eq!((g.id_competition, g.id_costume, g.score), (77, 5, 12.5));

        // 7 CreateMessage -> 8 QueryMessage
        let mut params = 2u32.to_le_bytes().to_vec();
        params.extend_from_slice(&1u32.to_le_bytes());
        params.extend_from_slice(&pid.to_le_bytes());
        params.extend_from_slice(&1u32.to_le_bytes());
        params.push(5u8);
        params.extend_from_slice(&1234u32.to_le_bytes());
        call(&mut app, &mut session, 7, &params);
        assert_eq!(app.state.messages[&pid].len(), 1);
        let reloaded = AppState::load(app.cfg.clone(), app.seed.clone(), None, tmp.clone()).unwrap();
        assert_eq!(reloaded.state.levels["alice"].len(), 2);
        assert!(reloaded.state.ghosts_saved.contains_key(&0xabc));
        let mut app = reloaded;
        let reply = call(&mut app, &mut session, 8, &[]);
        assert_eq!(u32_le(&reply, 16), 1);
        assert!(app.state.messages.is_empty());

        // 6 QueryUbisoftProfiles returns self
        let reply = call(&mut app, &mut session, 6, &[]);
        assert_eq!(u32_le(&reply, 16), 1);
        let mut off = 20usize;
        assert_eq!(u32_le(&reply, off), pid);
        off += 4;
        let name_len = u16::from_le_bytes([reply[off], reply[off + 1]]) as usize;
        assert!(name_len >= 6);
        assert_eq!(&reply[off + 2..off + 2 + 5], b"Alice");

        // 3 SaveProfile competition medals (yesterday daily normal scored)
        let now = now_ms();
        let past = build_challenge("2026-12-25-daily-normal", &app.cfg, &app.seed).unwrap();
        app.state.challenges.insert(past.id.clone(), past.clone());
        app.state.scores.entry(past.id.clone()).or_default().insert(
            "alice".to_string(),
            Entry {
                player_id: "alice".to_string(),
                name: "Alice".to_string(),
                time_ms: 0,
                distance: 100,
                lums: 0,
                deaths: 0,
                restarts: 0,
                completed: true,
                submitted_at: now,
                attempts: 1,
            },
        );
        let reply = call(&mut app, &mut session, 3, &[]);
        assert!(u16::from_le_bytes([reply[16], reply[17]]) >= 1);

        // 14 QueryCompetitionsInfos has real participant/rank/row data
        let reply = call(&mut app, &mut session, 14, &[]);
        assert_eq!(u32_le(&reply, 16), 4);
        let participants = u32_le(&reply, 24);
        assert!(participants >= 1);
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn country_ids_match_game_table() {
        assert_eq!(country_id("PL"), 177);
        assert_eq!(country_id("fr"), 76);
        assert_eq!(country_id("US"), 236);
        assert_eq!(country_id("XX"), 251);
        assert_eq!(country_id("??"), 0);
    }

    #[test]
    fn save_profile_stats_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("rl-rust-stats-{}", now_ms()));
        let cfg = normalize_config(&Value::Null).unwrap();
        let mut app = AppState::load(cfg, String::new(), None, tmp.clone()).unwrap();
        let mut p = app.player_for("alice");
        p.country = "PL".to_string();
        app.state.players.insert("alice".to_string(), p.clone());
        let mut params = Vec::new();
        params.extend_from_slice(&0xffffffffu32.to_le_bytes());
        params.push(42);
        params.extend_from_slice(&12345i32.to_le_bytes());
        params.extend_from_slice(&7u32.to_le_bytes());
        params.extend_from_slice(&1u16.to_le_bytes());
        params.extend_from_slice(&2u16.to_le_bytes());
        params.extend_from_slice(&3u16.to_le_bytes());
        params.extend_from_slice(&4u16.to_le_bytes());
        params.extend_from_slice(&98765u32.to_le_bytes());
        params.extend_from_slice(&321u16.to_le_bytes());
        params.extend_from_slice(&654u32.to_le_bytes());
        params.extend_from_slice(&55u16.to_le_bytes());
        let stats = parse_save_profile(&params).unwrap();
        assert_eq!(stats.cups(), 4 * 50 + 3 * 10 + 2 * 5 + 1);
        assert_eq!(stats.run_distance, 98765);
        assert_eq!(stats.jumps, 654);
        assert_eq!(stats.deaths, 55);
        assert_eq!(stats.currency, 12345);
        app.state.players.get_mut("alice").unwrap().stats = stats;
        let body = app.stats_leaderboard_body("cups", 2);
        assert!(body.len() > 20);
        assert_eq!(app.rich_profile_bytes(p.pid, now_ms()).len() > 40, true);
        let _ = fs::remove_dir_all(tmp);
    }
    #[test]
    fn security_limits_hold() {
        let tmp = std::env::temp_dir().join(format!("rl-rust-sec-{}", now_ms()));
        let cfg = normalize_config(&Value::Null).unwrap();
        let mut app = AppState::load(cfg, String::new(), Some("s3cret".to_string()), tmp.clone()).unwrap();
        assert!(valid_ubistorage_key("80000001_ca5650c7000003e8"));
        assert!(!valid_ubistorage_key("../x"));
        assert!(!valid_ubistorage_key("foo/bar"));
        assert!(!valid_ubistorage_key(""));
        let mut burst = 0;
        for _ in 0..20 {
            if app.allow_rate("k", 1000, 1.0, 5.0) {
                burst += 1;
            }
        }
        assert_eq!(burst, 5);
        assert!(!app.allow_rate("k", 1100, 1.0, 5.0));
        assert!(app.allow_rate("k", 2100, 1.0, 5.0));
        let admin = HashMap::from([("x-admin-token".to_string(), "s3cret".to_string())]);
        let wrong = HashMap::from([("x-admin-token".to_string(), "s3cret2".to_string())]);
        assert!(app.admin_allowed(&admin));
        assert!(!app.admin_allowed(&wrong));
        assert!(!app.admin_allowed(&HashMap::new()));
        assert_eq!(hex_preview(&[0, 1, 2, 3], 2), "0001...");
        let h = HashMap::from([("x-player-token".to_string(), "secret".to_string())]);
        assert_eq!(redacted_headers(&h).get("x-player-token").unwrap(), "<redacted>");
        let _ = fs::remove_dir_all(tmp);
    }

}
