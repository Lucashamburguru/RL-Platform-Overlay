use super::common::contains_ignore_ascii_case;

#[derive(PartialEq)]
pub(super) enum Highlight {
    Casual,
    Hoops,
}

fn short_name(name: &str) -> Option<&'static str> {
    let has = |part| contains_ignore_ascii_case(name, part);
    if has("duel") || has("1v1") {
        Some("1v1")
    } else if has("doubles") || has("2v2") {
        Some("2v2")
    } else if has("standard") || has("3v3") {
        Some("3v3")
    } else if has("unranked") || has("un-ranked") || has("casual") {
        Some("Casual")
    } else if has("hoops") {
        Some("Hoops")
    } else {
        None
    }
}

pub(super) fn compact_playlist_name(name: &str) -> String {
    short_name(name)
        .unwrap_or_else(|| name.trim_start_matches("Ranked ").trim())
        .to_owned()
}

pub(super) fn priority(id: i32, name: &str, highlight: Highlight) -> i32 {
    match short_name(crate::rank_playlists::name(id).unwrap_or(name)) {
        Some("1v1") => 0,
        Some("2v2") => 1,
        Some("3v3") => 2,
        Some("Casual") if highlight == Highlight::Casual => 3,
        Some("Hoops") if highlight == Highlight::Hoops => 3,
        _ => 10,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn known_ids_win_and_views_keep_their_own_fourth_row() {
        assert_eq!(priority(27, "2v2", Highlight::Hoops), 3);
        assert_eq!(priority(0, "Casual", Highlight::Hoops), 10);
        assert_eq!(priority(99, "Ranked Doubles", Highlight::Casual), 1);
    }
}
