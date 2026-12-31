#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SessionMode {
    Ones,
    Twos,
    Threes,
    Hoops,
    Dropshot,
    Snowday,
    Knockout,
    BulletBall,
    Quads,
    Rumble,
    Heatseeker,
    OtherPlaylist(i64),
    Freeplay,
    #[default]
    Unknown,
}

// Known public modes only; container IDs (private, tournament, training), unknown
// IDs and internal codenames intentionally fall through to payload hints.
// https://bakkesplugins.com/wiki/bakkesmod-sdk/code-snippets/playlist-id
// Legacy Solo Standard (12): python-rocket-league's rlapi.constants.
// Bullet Ball (92): observed Stats API capture, confirmed by the player.
const PLAYLIST_MODES: &[(i64, SessionMode, &str, &str)] = &[
    (1, SessionMode::Ones, "1v1", "ones"),
    (2, SessionMode::Twos, "2v2", "twos"),
    (3, SessionMode::Threes, "3v3", "threes"),
    (4, SessionMode::Quads, "4v4", "quads"),
    (10, SessionMode::Ones, "1v1", "ones"),
    (11, SessionMode::Twos, "2v2", "twos"),
    (12, SessionMode::Threes, "3v3", "threes"),
    (13, SessionMode::Threes, "3v3", "threes"),
    (15, SessionMode::Snowday, "Snow Day", "snowday"),
    (
        16,
        SessionMode::OtherPlaylist(16),
        "Rocket Labs",
        "rocket_labs",
    ),
    (17, SessionMode::Hoops, "Hoops", "hoops"),
    (18, SessionMode::Rumble, "Rumble", "rumble"),
    (23, SessionMode::Dropshot, "Dropshot", "dropshot"),
    (27, SessionMode::Hoops, "Hoops", "hoops"),
    (28, SessionMode::Rumble, "Rumble", "rumble"),
    (29, SessionMode::Dropshot, "Dropshot", "dropshot"),
    (30, SessionMode::Snowday, "Snow Day", "snowday"),
    (
        31,
        SessionMode::OtherPlaylist(31),
        "Ghost Hunt",
        "ghost_hunt",
    ),
    (
        32,
        SessionMode::OtherPlaylist(32),
        "Beach Ball",
        "beach_ball",
    ),
    (
        33,
        SessionMode::OtherPlaylist(33),
        "Spike Rush",
        "spike_rush",
    ),
    (
        35,
        SessionMode::OtherPlaylist(16),
        "Rocket Labs",
        "rocket_labs",
    ),
    (
        37,
        SessionMode::OtherPlaylist(37),
        "Dropshot Rumble",
        "dropshot_rumble",
    ),
    (38, SessionMode::Heatseeker, "Heatseeker", "heatseeker"),
    (
        41,
        SessionMode::OtherPlaylist(41),
        "Boomer Ball",
        "boomer_ball",
    ),
    (43, SessionMode::Heatseeker, "Heatseeker", "heatseeker"),
    (
        44,
        SessionMode::OtherPlaylist(44),
        "Winter Breakaway",
        "winter_breakaway",
    ),
    (46, SessionMode::OtherPlaylist(46), "Gridiron", "gridiron"),
    (
        47,
        SessionMode::OtherPlaylist(47),
        "Super Cube",
        "super_cube",
    ),
    (
        48,
        SessionMode::OtherPlaylist(48),
        "Tactical Rumble",
        "tactical_rumble",
    ),
    (
        49,
        SessionMode::OtherPlaylist(49),
        "Spring Loaded",
        "spring_loaded",
    ),
    (
        50,
        SessionMode::OtherPlaylist(50),
        "Speed Demon",
        "speed_demon",
    ),
    (
        52,
        SessionMode::OtherPlaylist(52),
        "Gotham City Rumble",
        "gotham_city_rumble",
    ),
    (54, SessionMode::Knockout, "Knockout", "knockout"),
    (61, SessionMode::Quads, "4v4", "quads"),
    (
        68,
        SessionMode::OtherPlaylist(68),
        "G-Force Frenzy",
        "g_force_frenzy",
    ),
    (73, SessionMode::Freeplay, "Freeplay", "freeplay"),
    (88, SessionMode::OtherPlaylist(88), "Jump Jam", "jump_jam"),
    (92, SessionMode::BulletBall, "Bullet Ball", "bullet_ball"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionModeSource {
    PlaylistId,
    LogPlaylistId,
    PlaylistMetadata,
    MapIdentifier,
    TeamCapacity,
    ActivePlayerCount,
    PlayerCount,
    PreviousLocked,
    FreeplayShape,
    #[default]
    Unknown,
}

impl SessionModeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::PlaylistId => "playlist_id",
            Self::LogPlaylistId => "launch_log_playlist_id",
            Self::PlaylistMetadata => "playlist_metadata",
            Self::MapIdentifier => "map_identifier",
            Self::TeamCapacity => "team_capacity",
            Self::ActivePlayerCount => "active_player_count",
            Self::PlayerCount => "player_count",
            Self::PreviousLocked => "previous_locked",
            Self::FreeplayShape => "freeplay_shape",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn is_more_authoritative_than(self, other: Self) -> bool {
        self.authority() > other.authority()
    }

    pub(crate) fn is_playlist(self) -> bool {
        matches!(
            self,
            Self::PlaylistId | Self::PlaylistMetadata | Self::LogPlaylistId
        )
    }

    fn authority(self) -> u8 {
        match self {
            Self::PlaylistId => 8,
            Self::LogPlaylistId => 6,
            Self::PlaylistMetadata => 7,
            Self::MapIdentifier => 5,
            Self::TeamCapacity => 4,
            Self::ActivePlayerCount => 3,
            Self::PlayerCount => 2,
            Self::PreviousLocked => 1,
            Self::FreeplayShape => 9,
            Self::Unknown => 0,
        }
    }
}

impl SessionMode {
    pub(crate) fn is_free_for_all(self) -> bool {
        matches!(self, Self::BulletBall | Self::Knockout)
    }

    pub(crate) fn from_playlist_id(id: i64) -> Option<Self> {
        PLAYLIST_MODES
            .iter()
            .find(|entry| entry.0 == id)
            .map(|entry| entry.1)
    }

    pub(crate) fn ranked_playlist_id(self) -> Option<i32> {
        crate::rank_playlists::ranked_id(self)
    }

    pub(crate) fn other_playlist_key(self) -> &'static str {
        PLAYLIST_MODES
            .iter()
            .find(|entry| entry.1 == self)
            .map_or("unknown", |entry| entry.3)
    }

    #[cfg(test)]
    pub(super) fn validate_playlist_table() {
        let mut ids = std::collections::HashSet::new();
        for &(id, mode, _, _) in PLAYLIST_MODES {
            assert!(ids.insert(id), "duplicate playlist {id}");
            assert_eq!(Self::from_playlist_id(id), Some(mode));
            assert_eq!(Self::from_hint(mode.label()), Some(mode));
        }
        for id in [-2, 0, 6, 8, 9, 19, 22, 24, 26, 34, 999] {
            assert_eq!(Self::from_playlist_id(id), None);
        }
    }

    pub fn infer(arena: Option<&str>, player_count: Option<usize>) -> Self {
        arena
            .and_then(Self::from_hint)
            .or_else(|| player_count.map(Self::from_player_count))
            .unwrap_or(Self::Unknown)
    }

    fn from_player_count(player_count: usize) -> Self {
        match player_count {
            0 | 1 => Self::Unknown,
            2 => Self::Ones,
            3..=4 => Self::Twos,
            _ => Self::Threes,
        }
    }

    pub(crate) fn from_hint(hint: &str) -> Option<Self> {
        let normalized = hint
            .trim()
            .to_ascii_lowercase()
            .replace(['-', ' ', '.'], "_");

        // Longer names first: Dropshot Rumble and Tactical Rumble are distinct modes.
        if let Some(entry) = PLAYLIST_MODES
            .iter()
            .filter(|entry| matches!(entry.1, Self::OtherPlaylist(_)))
            .find(|entry| {
                normalized.contains(&entry.2.to_ascii_lowercase().replace(['-', ' ', '.'], "_"))
            })
        {
            return Some(entry.1);
        }
        if normalized.contains("freeplay") {
            return Some(Self::Freeplay);
        }
        if normalized.contains("heatseeker") {
            return Some(Self::Heatseeker);
        }
        if normalized.contains("rumble") {
            return Some(Self::Rumble);
        }
        if normalized.contains("4v4") || normalized.contains("quads") || normalized == "chaos" {
            return Some(Self::Quads);
        }

        if normalized.contains("bulletball") || normalized.contains("bullet_ball") {
            return Some(Self::BulletBall);
        }

        if normalized.contains("hoops")
            || normalized.contains("dunkhouse")
            || normalized.contains("basket")
        {
            return Some(Self::Hoops);
        }

        if normalized.contains("dropshot")
            || normalized.contains("shattershot")
            || normalized.contains("core707")
        {
            return Some(Self::Dropshot);
        }

        if normalized.contains("hockey")
            || normalized.contains("snowy")
            || normalized.contains("snow_")
            || normalized.contains("winter")
            || normalized.contains("snowday")
        {
            return Some(Self::Snowday);
        }

        if normalized.starts_with("ko_")
            || normalized.contains("_ko_")
            || normalized.contains("knockout")
            || normalized.contains("calavera")
            || normalized.contains("quadron")
            || normalized.contains("carbon")
        {
            return Some(Self::Knockout);
        }

        if normalized.contains("1v1") || normalized.contains("duel") {
            return Some(Self::Ones);
        }

        if normalized.contains("2v2") || normalized.contains("doubles") {
            return Some(Self::Twos);
        }

        if normalized.contains("3v3") || normalized.contains("standard") {
            return Some(Self::Threes);
        }

        None
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ones => "1v1",
            Self::Twos => "2v2",
            Self::Threes => "3v3",
            Self::Hoops => "Hoops",
            Self::Dropshot => "Dropshot",
            Self::Snowday => "Snow Day",
            Self::Knockout => "Knockout",
            Self::BulletBall => "Bullet Ball",
            Self::Quads => "4v4",
            Self::Rumble => "Rumble",
            Self::Heatseeker => "Heatseeker",
            Self::OtherPlaylist(_) => PLAYLIST_MODES
                .iter()
                .find(|entry| entry.1 == self)
                .map_or("Unknown", |entry| entry.2),
            Self::Freeplay => "Freeplay",
            Self::Unknown => "Unknown",
        }
    }
}
