//! Read-only reconstruction of a replay's replicated actors. No live game state.
use crate::ui::dashboard::{ReplayBoard, ReplayPlayer};
use boxcars::{ActorId, Attribute, ParserBuilder, Vector3f};
use std::{collections::HashMap, io::Read, path::Path, sync::Arc};

const BLADE_CAR: &str = "GameInfo_BladeBall.GameInfo.GameInfo_BladeBall:Archetype.CarArchetype";

fn is_car(kind: &str) -> bool {
    kind.starts_with("Archetypes.Car.") || kind == BLADE_CAR
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Court {
    Soccer,
    Hoops,
    Vent,
}

pub(super) struct Clip {
    pub court: Court,
    pub frames: Vec<Sample>,
    pub goals: Vec<Goal>,
    pub players: Vec<(usize, String)>,
}

pub(super) struct Goal {
    pub time: f32,
    pub team: Option<i32>,
    pub scorer: String,
}

pub(super) struct Sample {
    pub time: f32,
    pub board: Arc<ReplayBoard>,
    pub bodies: Vec<Body>,
}

#[derive(Clone)]
pub(super) struct Body {
    pub style: super::cars::Style,
    pub serial: usize,
    pub player: Option<usize>,
    pub ball: bool,
    pub position: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub name: Arc<str>,
    pub team: Option<u8>,
}

#[derive(Default)]
struct Actor {
    serial: usize,
    body: Option<Body>,
    player: Option<ActorId>,
    team: Option<ActorId>,
    side: Option<u8>,
    name: Arc<str>,
    located: bool,
    body_ids: [u32; 2],
    stats: ReplayPlayer,
    vehicle: Option<ActorId>,
    boost: Option<u8>,
}

impl Actor {
    fn style(&self, team: Option<u8>) -> super::cars::Style {
        let [blue, orange] = self.body_ids;
        super::cars::Style::from_id(match team {
            Some(0) => blue,
            Some(1) => orange,
            _ if blue == orange => blue,
            _ => 0,
        })
    }
}
fn boost_percent(raw: u8) -> u8 {
    ((u16::from(raw) * 100 + 127) / 255) as u8
}

// Read the player replication actors directly. Cars can disappear during a
// demolition, and more than one player can have the same display name.
fn scoreboard(
    actors: &HashMap<ActorId, Actor>,
    scores: [u32; 2],
    seconds: Option<u32>,
    overtime: bool,
    blade_ball: bool,
) -> ReplayBoard {
    let mut players = Vec::new();
    let mut boosts = HashMap::new();
    for component in actors.values() {
        if let Some(boost) = component.boost
            && let Some(car) = component.vehicle.and_then(|v| actors.get(&v))
            && let Some(player) = car.player
        {
            boosts.insert(player, boost);
        }
    }
    for (&id, actor) in actors {
        if actor.name.is_empty() {
            continue;
        }
        let Some(team) = actor
            .team
            .and_then(|id| actors.get(&id))
            .and_then(|t| t.side)
        else {
            continue;
        };
        players.push((
            id,
            ReplayPlayer {
                team,
                name: actor.name.clone(),
                boost: boosts.get(&id).copied(),
                ..actor.stats.clone()
            },
        ));
    }
    players.sort_unstable_by_key(|(id, p)| (p.team, std::cmp::Reverse(p.score), *id));
    ReplayBoard {
        blade_ball,
        scores,
        seconds,
        overtime,
        players: players.into_iter().map(|(_, p)| p).collect(),
    }
}

// Use the arena, not the ball archetype (custom soccer matches can use a basketball).
pub(super) fn is_hoops(map: &str, objects: &[String]) -> bool {
    let map = map.trim().to_ascii_lowercase();
    matches!(
        map.strip_suffix(".upk").unwrap_or(&map),
        "hoopsstadium_p"
            | "hoopsstreet_p"
            | "hoops_dunkhouse"
            | "hoops_theblock"
            | "dunk house"
            | "the block"
    ) || (map.is_empty()
        && objects
            .iter()
            .any(|name| name.contains(":PersistentLevel.GoalVolume_Hoops_TA_")))
}

impl Clip {
    pub fn load(path: &Path) -> Result<Self, String> {
        const LIMIT: u64 = 16 * 1024 * 1024;
        let file =
            std::fs::File::open(path).map_err(|_| "Cannot open replay. Refresh the library.")?;
        let mut bytes = Vec::new();
        file.take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Cannot read replay.")?;
        if bytes.len() as u64 > LIMIT {
            return Err("Viewer supports replay files up to 16 MiB.".into());
        }
        crate::replay_metadata::validate_replay_bytes_strict(&bytes)?;
        let replay = ParserBuilder::new(&bytes)
            .must_parse_network_data()
            .parse()
            .map_err(|_| "Unsupported replay format or damaged movement data.")?;
        let mut info = crate::replay_metadata::ReplayMetadataEntry::default();
        crate::replay_metadata::apply_properties(&mut info, &replay.properties);
        let blade_ball = replay.objects.iter().any(|name| name == BLADE_CAR);
        let court = if super::super::is_vent(&info.map_name) {
            Court::Vent
        } else if is_hoops(&info.map_name, &replay.objects) {
            Court::Hoops
        } else {
            Court::Soccer
        };
        let network = replay.network_frames.ok_or("Missing movement data.")?;
        let mut frames = Vec::new();
        let mut actors = HashMap::<ActorId, Actor>::new();
        let mut serial = 0;
        let mut players = std::collections::BTreeMap::new();
        let mut samples = 0;
        let object = |id: boxcars::ObjectId| {
            replay
                .objects
                .get(usize::from(id))
                .map_or("", String::as_str)
        };
        let start = network.frames.first().ok_or("No recorded frames.")?.time;
        let mut last = 0.0;
        let mut scores = [0; 2];
        let mut seconds = None;
        let mut overtime = false;
        let mut board = Arc::new(ReplayBoard::default());
        for frame in network.frames {
            let time = frame.time - start;
            if !time.is_finite() || time < last || frames.len() >= 120_000 {
                return Err("Unsupported replay length or timeline.".into());
            }
            last = time;
            for id in frame.deleted_actors {
                actors.remove(&id);
                // Channel IDs can be reused after demolitions and disconnects.
                for actor in actors.values_mut() {
                    if actor.vehicle == Some(id) {
                        actor.vehicle = None;
                    }
                    if actor.player == Some(id) {
                        actor.player = None;
                    }
                    if actor.team == Some(id) {
                        actor.team = None;
                    }
                }
            }
            for spawn in frame.new_actors {
                let kind = object(spawn.object_id);
                serial += 1;
                let mut actor = Actor {
                    serial,
                    ..Default::default()
                };
                let ball = kind.starts_with("Archetypes.Ball.");
                if ball || is_car(kind) {
                    actor.body = Some(Body {
                        style: Default::default(),
                        serial,
                        player: None,
                        ball,
                        position: [0.; 3],
                        forward: [1., 0., 0.],
                        up: [0., 0., 1.],
                        name: Arc::default(),
                        team: None,
                    });
                }
                actor.side = match kind {
                    "Archetypes.Teams.Team0" => Some(0),
                    "Archetypes.Teams.Team1" => Some(1),
                    _ => None,
                };
                actors.insert(spawn.actor_id, actor);
            }
            for change in frame.updated_actors {
                let Some(actor) = actors.get_mut(&change.actor_id) else {
                    continue;
                };
                match (object(change.object_id), change.attribute) {
                    ("TAGame.PRI_TA:ClientLoadouts", Attribute::TeamLoadout(loadouts)) => {
                        actor.body_ids = [loadouts.blue.body, loadouts.orange.body];
                    }
                    ("TAGame.PRI_TA:ClientLoadout", Attribute::Loadout(loadout)) => {
                        actor.body_ids = [loadout.body; 2];
                    }
                    ("Engine.TeamInfo:Score", Attribute::Int(n)) => {
                        if let Some(side) = actor.side {
                            scores[side as usize] = n.max(0) as u32;
                        }
                    }
                    ("TAGame.GameEvent_Soccar_TA:SecondsRemaining", Attribute::Int(n)) => {
                        seconds = u32::try_from(n).ok()
                    }
                    ("TAGame.GameEvent_Soccar_TA:bOverTime", Attribute::Boolean(value)) => {
                        overtime = value
                    }
                    ("TAGame.PRI_TA:MatchScore", Attribute::Int(n)) => {
                        actor.stats.score = n.max(0) as u32
                    }
                    ("TAGame.PRI_TA:MatchGoals", Attribute::Int(n)) => {
                        actor.stats.goals = n.max(0) as u32
                    }
                    ("TAGame.PRI_TA:MatchAssists", Attribute::Int(n)) => {
                        actor.stats.assists = n.max(0) as u32
                    }
                    ("TAGame.PRI_TA:MatchSaves", Attribute::Int(n)) => {
                        actor.stats.saves = n.max(0) as u32
                    }
                    ("TAGame.PRI_TA:MatchBreakoutDamage", Attribute::Int(n)) => {
                        if let Ok(value) = u32::try_from(n) {
                            actor.stats.damage = Some(value);
                        }
                    }
                    ("TAGame.PRI_TA:MatchShots", Attribute::Int(n)) => {
                        actor.stats.shots = n.max(0) as u32
                    }
                    ("TAGame.CarComponent_TA:Vehicle", Attribute::ActiveActor(link)) => {
                        actor.vehicle = link.active.then_some(link.actor)
                    }
                    (
                        "TAGame.CarComponent_Boost_TA:ReplicatedBoost",
                        Attribute::ReplicatedBoost(b),
                    ) => actor.boost = Some(boost_percent(b.boost_amount)),
                    ("TAGame.CarComponent_Boost_TA:ReplicatedBoostAmount", Attribute::Byte(b)) => {
                        actor.boost = Some(boost_percent(b))
                    }
                    (_, Attribute::RigidBody(rb)) => {
                        let Some(body) = actor.body.as_mut() else {
                            continue;
                        };
                        let Vector3f { x, y, z } = rb.location;
                        let q = rb.rotation;
                        body.position = [x, y, z];
                        body.forward = [
                            1. - 2. * (q.y * q.y + q.z * q.z),
                            2. * (q.x * q.y + q.w * q.z),
                            2. * (q.x * q.z - q.w * q.y),
                        ];
                        body.up = [
                            2. * (q.x * q.z + q.w * q.y),
                            2. * (q.y * q.z - q.w * q.x),
                            1. - 2. * (q.x * q.x + q.y * q.y),
                        ];
                        actor.located = body
                            .position
                            .iter()
                            .chain(&body.forward)
                            .chain(&body.up)
                            .all(|n| n.is_finite());
                    }
                    ("Engine.Pawn:PlayerReplicationInfo", Attribute::ActiveActor(link)) => {
                        actor.player = link.active.then_some(link.actor)
                    }
                    ("Engine.PlayerReplicationInfo:Team", Attribute::ActiveActor(link)) => {
                        actor.team = link.active.then_some(link.actor)
                    }
                    ("Engine.PlayerReplicationInfo:PlayerName", Attribute::String(name)) => {
                        actor.name = name.into()
                    }
                    _ => {}
                }
            }
            let mut bodies = Vec::new();
            for actor in actors.values().filter(|a| a.located) {
                let Some(mut body) = actor.body.clone() else {
                    continue;
                };
                if let Some(player) = actor.player.and_then(|id| actors.get(&id)) {
                    body.player = Some(player.serial);
                    body.name = player.name.clone();
                    body.team = player
                        .team
                        .and_then(|id| actors.get(&id))
                        .and_then(|team| team.side);
                    body.style = player.style(body.team);
                    if !body.ball && !body.name.is_empty() && players.len() < 64 {
                        players.entry(player.serial).or_insert_with(|| {
                            let side = match body.team {
                                _ if blade_ball => "Player",
                                Some(0) => "Blue",
                                Some(1) => "Orange",
                                _ => "Player",
                            };
                            format!(
                                "{side} · {}",
                                body.name
                                    .chars()
                                    .filter(|c| !c.is_control())
                                    .take(22)
                                    .collect::<String>()
                            )
                        });
                    }
                }
                samples += 1;
                if samples > 1_000_000 || bodies.len() >= 64 {
                    return Err("Too many recorded objects for playback.".into());
                }
                bodies.push(body);
            }
            bodies.sort_unstable_by_key(|b| b.serial);
            let next = scoreboard(&actors, scores, seconds, overtime, blade_ball);
            if next.players.len() > 64 {
                return Err("Too many players for replay playback.".into());
            }
            if next != *board {
                board = Arc::new(next);
            }
            frames.push(Sample {
                time,
                bodies,
                board: board.clone(),
            });
        }
        if last <= 0. || samples == 0 {
            return Err("No playable movement data.".into());
        }
        let goals = info
            .goals
            .iter()
            .filter_map(|g| {
                frames.get(usize::try_from(g.frame?).ok()?).map(|f| Goal {
                    time: f.time,
                    team: g.team,
                    scorer: g
                        .player_name
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(32)
                        .collect(),
                })
            })
            .collect();
        Ok(Self {
            court,
            frames,
            goals,
            players: players.into_iter().collect(),
        })
    }

    pub fn duration(&self) -> f32 {
        self.frames.last().map_or(0., |f| f.time)
    }

    fn index(&self, time: f32) -> usize {
        self.frames
            .partition_point(|f| f.time <= time)
            .saturating_sub(1)
    }

    pub fn step(&self, time: f32, forward: bool) -> f32 {
        let index = if forward {
            self.frames
                .partition_point(|f| f.time <= time)
                .min(self.frames.len() - 1)
        } else {
            self.frames
                .partition_point(|f| f.time < time)
                .saturating_sub(1)
        };
        self.frames[index].time
    }

    pub fn board_at(&self, time: f32) -> Arc<ReplayBoard> {
        self.frames[self.index(time)].board.clone()
    }

    pub fn at(&self, time: f32) -> Vec<Body> {
        let index = self.index(time);
        let a = &self.frames[index];
        let mut result = a.bodies.clone();
        if let Some(b) = self.frames.get(index + 1) {
            let span = b.time - a.time;
            if span > 0. && span < 0.25 {
                let t = ((time - a.time) / span).clamp(0., 1.);
                for body in &mut result {
                    if let Some(next) = b.bodies.iter().find(|n| n.serial == body.serial) {
                        // Do not draw an interpolated flight across a kickoff reset.
                        if (0..3).all(|i| (next.position[i] - body.position[i]).abs() < 900.) {
                            for i in 0..3 {
                                body.up[i] += (next.up[i] - body.up[i]) * t;
                                body.forward[i] += (next.forward[i] - body.forward[i]) * t;
                                body.position[i] += (next.position[i] - body.position[i]) * t;
                            }
                        }
                    }
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn blade_ball_vehicles_exclude_components_and_ball_spawners() {
        assert!(super::is_car(super::BLADE_CAR));
        assert!(super::is_car("Archetypes.Car.Car_Default"));
        for suffix in [".Boost", ".Dodge", ".Jump", ".StunlockArchetype"] {
            assert!(!super::is_car(&format!("{}{suffix}", super::BLADE_CAR)));
        }
        assert!(!super::is_car("Archetypes.Ball.Ball_Blade"));
    }

    #[test]
    fn viewer_uses_matching_team_preset() {
        use super::super::cars::Style;
        let player = super::Actor {
            body_ids: [23, 4284],
            ..Default::default()
        };
        assert_eq!(player.style(Some(0)), Style::Buggy);
        assert_eq!(player.style(Some(1)), Style::Hatch);
        assert_eq!(player.style(None), Style::Sport);
        assert_eq!(Style::from_id(403), Style::Coupe);
        assert_eq!(Style::from_id(u32::MAX), Style::Sport);
    }

    #[test]
    fn viewer_recognizes_hoops_arenas_and_legacy_headers() {
        for map in [
            "HoopsStadium_P",
            "hoopsStreet_p",
            "HoopsStadium_P.upk",
            "The Block",
            "Dunk House",
        ] {
            assert!(super::is_hoops(map, &[]));
        }
        assert!(super::is_hoops(
            "",
            &["HoopsStreet_P.TheWorld:PersistentLevel.GoalVolume_Hoops_TA_1".into()]
        ));
        assert!(!super::is_hoops(
            "Stadium_P",
            &["Archetypes.Ball.Ball_BasketBall".into()]
        ));
        assert!(!super::is_hoops("", &[]));
    }
    use super::*;
    #[test]
    fn viewer_scoreboard_tracks_players_across_demolitions() {
        let mut actors = HashMap::from([
            (
                ActorId(1),
                Actor {
                    side: Some(1),
                    ..Default::default()
                },
            ),
            (
                ActorId(2),
                Actor {
                    name: "Same".into(),
                    team: Some(ActorId(1)),
                    stats: ReplayPlayer {
                        score: 120,
                        goals: 1,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ),
            (
                ActorId(3),
                Actor {
                    name: "Same".into(),
                    team: Some(ActorId(1)),
                    ..Default::default()
                },
            ),
            (
                ActorId(4),
                Actor {
                    player: Some(ActorId(2)),
                    ..Default::default()
                },
            ),
            (
                ActorId(5),
                Actor {
                    vehicle: Some(ActorId(4)),
                    boost: Some(boost_percent(128)),
                    ..Default::default()
                },
            ),
        ]);
        let board = scoreboard(&actors, [0, 1], Some(240), false, false);
        assert_eq!(board.players.len(), 2);
        assert_eq!(board.players[0].boost, Some(50));
        assert_eq!(board.players[1].boost, None);
        actors.remove(&ActorId(4));
        let after = scoreboard(&actors, [0, 1], Some(239), false, false);
        assert_eq!(after.players[0].boost, None);
        assert_eq!(after.players[0].goals, 1);
        assert_eq!(after.players[0].score, 120);
    }

    // Public test fixture from rlrml/subtr-actor.
    #[test]
    #[ignore = "set RL_DROPSHOT_TEST_FILE to replay-format-2026-06-19-v868-32-net11-dropshot-breakout.replay"]
    fn viewer_dropshot_counter() {
        let path = std::env::var_os("RL_DROPSHOT_TEST_FILE").unwrap();
        let clip = Clip::load(Path::new(&path)).unwrap();
        let totals = |t| {
            clip.board_at(t)
                .players
                .iter()
                .map(|p| p.damage)
                .collect::<Vec<_>>()
        };
        let end = clip.duration();
        eprintln!(
            "Damage samples {:?} {:?} {:?}",
            totals(end * 0.1),
            totals(end * 0.5),
            totals(end)
        );
        assert!(totals(end).into_iter().flatten().any(|n| n > 0));
        assert_ne!(totals(end), totals(end * 0.1));
        let board = clip.board_at(end);
        let teams = [0, 1].map(|team| {
            crate::ui::dashboard::damage_total(
                board
                    .players
                    .iter()
                    .filter(|p| p.team == team)
                    .map(|p| p.damage),
            )
        });
        assert_eq!(teams, [Some(47), Some(135)]);
    }

    #[test]
    #[ignore = "requires RL_VIEWER_TEST_FILE pointing to a local replay"]
    fn viewer_local_file() {
        let path = std::env::var_os("RL_VIEWER_TEST_FILE").expect("set RL_VIEWER_TEST_FILE");
        let clip = Clip::load(Path::new(&path)).unwrap();
        assert!(!clip.players.is_empty());
        super::super::field::check_motion(&clip, clip.frames.iter().map(|f| f.time));
        let current = clip.board_at(clip.duration() * 0.45);
        eprintln!(
            "Replay stats: {} players, {} boosts, {} points, score {:?} to {:?}, clock {:?}",
            current.players.len(),
            current.players.iter().filter(|p| p.boost.is_some()).count(),
            current.players.iter().map(|p| p.score).sum::<u32>(),
            current.scores,
            clip.board_at(clip.duration()).scores,
            current.seconds
        );
        assert!(!current.players.is_empty());
        let bodies = clip.at(clip.duration() * 0.45);
        eprintln!(
            "{} frames, {}s, {} goals, {} bodies, {} named, {} teams assigned, max coordinate {}",
            clip.frames.len(),
            clip.duration(),
            clip.goals.len(),
            bodies.len(),
            bodies.iter().filter(|b| !b.name.is_empty()).count(),
            bodies.iter().filter(|b| b.team.is_some()).count(),
            bodies
                .iter()
                .flat_map(|b| b.position)
                .map(f32::abs)
                .fold(0., f32::max)
        );
        assert!(bodies.iter().any(|b| b.ball));
        assert!(
            bodies
                .iter()
                .any(|b| !b.ball && b.team.is_some() && !b.name.is_empty())
        );
    }
}
