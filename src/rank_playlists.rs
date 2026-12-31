use crate::session::SessionMode::{self, *};

// A provider may report old or aggregate ratings that are never selected
// for live play. Only the canonical ranked ID maps back to each live mode.
const PLAYLISTS: &[(i32, &str, Option<SessionMode>)] = &[
    (0, "Casual", None),
    (10, "Ranked Duel 1v1", Some(Ones)),
    (11, "Ranked Doubles 2v2", Some(Twos)),
    (12, "Solo Standard 3v3", None),
    (13, "Ranked Standard 3v3", Some(Threes)),
    (27, "Ranked Hoops", Some(Hoops)),
    (28, "Ranked Rumble", Some(Rumble)),
    (29, "Ranked Dropshot", Some(Dropshot)),
    (30, "Ranked Snow Day", Some(Snowday)),
    (34, "Tournament", None),
    (61, "Ranked Quads 4v4", Some(Quads)),
    (63, "Playlist 63", None),
];

pub(crate) fn ranked_id(mode: SessionMode) -> Option<i32> {
    PLAYLISTS
        .iter()
        .find(|entry| entry.2 == Some(mode))
        .map(|entry| entry.0)
}

pub(crate) fn name(id: i32) -> Option<&'static str> {
    PLAYLISTS
        .iter()
        .find(|entry| entry.0 == id)
        .map(|entry| entry.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_ranks_agree_with_live_session_modes() {
        for &(id, _, mode) in PLAYLISTS {
            if let Some(mode) = mode {
                assert_eq!(ranked_id(mode), Some(id));
                assert_eq!(SessionMode::from_playlist_id(id.into()), Some(mode));
            }
        }
    }
}
