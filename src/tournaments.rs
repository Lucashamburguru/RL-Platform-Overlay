//! Official schedules are independent of player identity and match state.
use crate::{mmr::MmrError, state::AppState};
use arc_swap::ArcSwap;
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct ScheduleState {
    pub snapshot: ArcSwap<Snapshot>,
    pub viewing: AtomicBool,
    pub refresh: AtomicBool,
}

#[derive(Clone, Default)]
pub(crate) struct Snapshot {
    pub requested: String,
    pub region: String,
    pub events: Arc<[Event]>,
    pub updated: Option<DateTime<Local>>,
    pub loading: bool,
    retry_after: Option<Instant>,
    pub error: Option<&'static str>,
}

impl Snapshot {
    pub fn retry_ready(&self) -> bool {
        self.retry_after.is_none_or(|time| Instant::now() >= time)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Event {
    pub start: DateTime<Local>,
    pub label: String,
}

#[derive(Deserialize)]
struct Response {
    region: String,
    schedules: Vec<Schedule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Schedule {
    time: i64,
    tournaments: Vec<Tournament>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Tournament {
    title: Option<String>,
    start_time: Option<i64>,
    game_mode: Option<u32>,
    team_size: u8,
}

fn timestamp(value: i64) -> Option<DateTime<Local>> {
    let utc = if value >= 1_000_000_000_000 {
        DateTime::<Utc>::from_timestamp_millis(value)
    } else {
        DateTime::<Utc>::from_timestamp(value, 0)
    }?;
    Some(utc.with_timezone(&Local))
}

fn parse(body: &str, requested: &str) -> Result<(String, Vec<Event>), &'static str> {
    const INVALID: &str = "The tournament service returned an invalid schedule.";
    let data: Response = serde_json::from_str(body).map_err(|_| INVALID)?;
    if data.region.trim().is_empty()
        || data.region.len() > 32
        || (!requested.is_empty() && !data.region.eq_ignore_ascii_case(requested))
    {
        return Err(INVALID);
    }
    let mut events = Vec::new();
    for slot in data.schedules {
        for game in slot.tournaments {
            let start = timestamp(game.start_time.filter(|t| *t > 0).unwrap_or(slot.time))
                .ok_or(INVALID)?;
            let size = game.team_size;
            let mode = game.title.as_deref().unwrap_or_default().trim();
            let mode = if mode.is_empty() {
                match game.game_mode {
                    Some(0) => "Soccar".into(),
                    Some(id) => format!("Mode {id}"),
                    None => "Tournament".into(),
                }
            } else {
                mode.chars().filter(|c| !c.is_control()).take(64).collect()
            };
            let teams = format!("{size}v{size}");
            let label = if size == 0 || mode.to_lowercase().contains(&teams) {
                mode
            } else {
                format!("{teams} · {mode}")
            };
            events.push(Event { start, label });
        }
    }
    events.sort_unstable_by(|a, b| (a.start, &a.label).cmp(&(b.start, &b.label)));
    events.dedup();
    Ok((data.region, events))
}

fn message(err: MmrError) -> &'static str {
    match err {
        MmrError::HttpStatus(404) => {
            "The rank service does not currently offer tournament schedules."
        }
        MmrError::HttpStatus(400) => "This region is unavailable. Try the service default.",
        MmrError::HttpStatus(401 | 403) => "The rank service denied access to tournaments.",
        MmrError::HttpStatus(429) => {
            "Request limit reached. The schedule will retry automatically."
        }
        _ => "Could not load tournaments. The schedule will retry automatically.",
    }
}

// One worker coalesces UI requests. Only the open tab or opt-in reminders keep it active.
pub(crate) fn start(state: Arc<AppState>) {
    tokio::spawn(async move {
        let service = &state.tournaments;
        let mut next = Instant::now();

        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let viewing = service.viewing.swap(false, Ordering::Relaxed);
            let refresh = service.refresh.swap(false, Ordering::Relaxed);
            let requested = {
                let config = state.system.config.load();
                if !viewing && !refresh && !config.tournament_reminders {
                    continue;
                }
                config.tournament_region.clone()
            };
            let mut snapshot = (**service.snapshot.load()).clone();
            let now = Instant::now();
            if snapshot.requested != requested {
                snapshot = Snapshot {
                    requested: requested.clone(),
                    ..Default::default()
                };
            } else if now < next && (!refresh || !snapshot.retry_ready()) {
                continue;
            }
            snapshot.loading = true;
            service.snapshot.store(Arc::new(snapshot.clone()));
            state.request_ui_repaint();
            let result = match crate::mmr_service::fetch_schedule(&requested).await {
                Ok(body) => parse(&body, &requested),
                Err(err) => Err(message(err)),
            };
            if state.system.config.load().tournament_region != requested {
                next = Instant::now();
                continue;
            }
            snapshot.loading = false;
            match result {
                Ok((region, events)) => {
                    snapshot.events = events.into();
                    snapshot.region = region;
                    snapshot.updated = Some(Local::now());
                    snapshot.error = None;
                }
                Err(reason) => snapshot.error = Some(reason),
            }
            next = Instant::now() + Duration::from_secs(300);
            snapshot.retry_after = Some(Instant::now() + Duration::from_secs(5));
            service.snapshot.store(Arc::new(snapshot));
            state.request_ui_repaint();
        }
    });
}

#[cfg(test)]
impl Snapshot {
    pub fn sample() -> Self {
        let now = Local::now();
        let events = [
            (12, "2v2 Soccar"),
            (27, "2v2 Soccar (2nd Chance)"),
            (132, "3v3 Soccar"),
            (147, "3v3 Soccar (2nd Chance)"),
            (192, "2v2 Pentathlon"),
            (207, "2v2 Pentathlon (2nd Chance)"),
            (1452, "3v3 Rumble"),
        ]
        .into_iter()
        .map(|(minutes, label)| Event {
            start: now + chrono::Duration::minutes(minutes),
            label: label.into(),
        })
        .collect();
        Self {
            region: "USW".into(),
            events,
            updated: Some(now),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_orders_deduplicates_and_keeps_second_chance_times() {
        let body = r#"{"region":"USW","schedules":[{"Time":1797375600,"Tournaments":[
            {"Title":"2v2 Soccar (2nd Chance)","StartTime":1797376500,"TeamSize":2,"Region":"USC"},
            {"Title":"2v2 Soccar","StartTime":1797375600,"TeamSize":2},
            {"Title":"2v2 Soccar","StartTime":1797375600,"TeamSize":2},
            {"GameMode":0,"TeamSize":3}]}]}"#;
        let (region, events) = parse(body, "USW").unwrap();
        assert_eq!(region, "USW");
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].label, "2v2 Soccar");
        assert_eq!(events[1].label, "3v3 · Soccar");
        assert_eq!(events[2].start.timestamp(), 1797376500);
        assert_eq!(events[2].label, "2v2 Soccar (2nd Chance)");
        assert!(parse(body, "EU").is_err());
    }

    #[test]
    fn valid_empty_schedule_is_distinct_from_provider_failure() {
        assert!(
            parse(r#"{"region":"EU","schedules":[]}"#, "")
                .unwrap()
                .1
                .is_empty()
        );
        assert!(parse(r#"{"error":"private detail"}"#, "").is_err());
        assert!(
            parse(
                r#"{"region":"EU","schedules":[{"Time":0,"Tournaments":[{}]}]}"#,
                ""
            )
            .is_err()
        );
    }
}
