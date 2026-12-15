//! Offline previews from the RLStats gallery. See assets/arenas/README.md.
use eframe::egui;

struct Arena {
    code: &'static str,
    name: &'static str,
    image: egui::ImageSource<'static>,
}

macro_rules! arena {
    ($code:literal, $name:literal) => {
        Arena {
            code: $code,
            name: $name,
            image: egui::include_image!(concat!("../../../assets/arenas/", $code, ".jpg")),
        }
    };
}

static ARENAS: &[Arena] = &[
    arena!("underwater_p", "AquaDome"),
    arena!("underwater_grs_p", "AquaDome (Shallows)"),
    arena!("park_p", "Beckwith Park"),
    arena!("park_night_p", "Beckwith Park (Midnight)"),
    arena!("park_snowy_p", "Beckwith Park (Snowy)"),
    arena!("park_rainy_p", "Beckwith Park (Stormy)"),
    arena!("park_bman_p", "Beckwith Park (Gotham Night)"),
    arena!("mall_day_p", "Boostfield Mall"),
    arena!("cs_p", "Champions Field"),
    arena!("cs_day_p", "Champions Field (Day)"),
    arena!("swoosh_p", "Champions Field (Nike FC)"),
    arena!("bb_p", "Champions Field (NFL)"),
    arena!("outlaw_p", "Deadeye Canyon"),
    arena!("outlaw_oasis_p", "Deadeye Canyon (Oasis)"),
    arena!("stadium_p", "DFH Stadium"),
    arena!("stadium_10a_p", "DFH Stadium (10th Anniversary)"),
    arena!("stadium_race_day_p", "DFH Stadium (Circuit)"),
    arena!("stadium_day_p", "DFH Stadium (Day)"),
    arena!("stadium_winter_p", "DFH Stadium (Snowy)"),
    arena!("stadium_foggy_p", "DFH Stadium (Stormy)"),
    arena!("woods_p", "Drift Woods"),
    arena!("woods_night_p", "Drift Woods (Night)"),
    arena!("ff_dusk_p", "Estadio Vida (Dusk)"),
    arena!("farm_p", "Farmstead"),
    arena!("farm_night_p", "Farmstead (Night)"),
    arena!("farm_grs_p", "Farmstead (Pitched)"),
    arena!("farm_hw_p", "Farmstead (Spooky)"),
    arena!("farm_upsidedown_p", "Farmstead (The Upside Down)"),
    arena!("chn_stadium_p", "Forbidden Temple"),
    arena!("chn_stadium_day_p", "Forbidden Temple (Day)"),
    arena!("fni_stadium_p", "Forbidden Temple (Fire & Ice)"),
    arena!("uf_day_p", "Futura Garden"),
    arena!("eurostadium_p", "Mannfield"),
    arena!("eurostadium_dusk_p", "Mannfield (Dusk)"),
    arena!("eurostadium_night_p", "Mannfield (Night)"),
    arena!("eurostadium_snownight_p", "Mannfield (Snowy)"),
    arena!("eurostadium_rainy_p", "Mannfield (Stormy)"),
    arena!("neotokyo_standard_p", "Neo Tokyo"),
    arena!("neotokyo_arcade_p", "Neo Tokyo (Arcade)"),
    arena!("neotokyo_toon_p", "Neo Tokyo (Comic)"),
    arena!("neotokyo_hax_p", "Neo Tokyo (Hacked)"),
    arena!("music_p", "Neon Fields"),
    arena!("cs_hw_p", "Rivals Arena"),
    arena!("beach_p", "Salty Shores"),
    arena!("beach_night_p", "Salty Shores (Night)"),
    arena!("beach_night_grs_p", "Salty Shores (Salty Fest)"),
    arena!("street_p", "Sovereign Heights"),
    arena!("arc_standard_p", "Starbase ARC"),
    arena!("arc_darc_p", "Starbase ARC (Aftermath)"),
    arena!("trainstation_p", "Urban Central"),
    arena!("trainstation_dawn_p", "Urban Central (Dawn)"),
    arena!("trainstation_night_p", "Urban Central (Night)"),
    arena!("trainstation_spooky_p", "Urban Central (Spooky)"),
    arena!("utopiastadium_p", "Utopia Coliseum"),
    arena!("utopiastadium_dusk_p", "Utopia Coliseum (Dusk)"),
    arena!("utopiastadium_lux_p", "Utopia Coliseum (Gilded)"),
    arena!("utopiastadium_snow_p", "Utopia Coliseum (Snowy)"),
    arena!("wasteland_s_p", "Wasteland"),
    arena!("wasteland_night_s_p", "Wasteland (Night)"),
    arena!("wasteland_grs_p", "Wasteland (Pitched)"),
    arena!("arc_p", "Arctagon"),
    arena!("wasteland_p", "Badlands"),
    arena!("wasteland_night_p", "Badlands (Night)"),
    arena!("labs_pillarheat_p", "Barricade"),
    arena!("labs_basin_p", "Basin"),
    arena!("ko_calavera_p", "Calavera"),
    arena!("ko_carbon_p", "Carbon"),
    arena!("labs_pillarwings_p", "Colossus"),
    arena!("shattershot_p", "Core 707"),
    arena!("labs_corridor_p", "Corridor"),
    arena!("labs_cosmic_v4_p", "Cosmic"),
    arena!("labs_cosmic_p", "Cosmic (Old)"),
    arena!("labs_doublegoal_v2_p", "Double Goal"),
    arena!("labs_doublegoal_p", "Double Goal (Old)"),
    arena!("hoopsstadium_p", "Dunk House"),
    arena!("labs_holyfield_space_p", "Force Field"),
    arena!("labs_galleon_p", "Galleon"),
    arena!("labs_galleon_mast_p", "Galleon Retro"),
    arena!("labs_pillarglass_p", "Hourglass"),
    arena!("labs_holyfield_p", "Loophole"),
    arena!("labs_4v4_arena15_blackout_p", "Midnight Metro (Quads)"),
    arena!("labs_octagon_02_p", "Octagon"),
    arena!("labs_octagon_p", "Octagon (Old)"),
    arena!("labs_circlepillars_p", "Pillars"),
    arena!("ko_quadron_p", "Quadron"),
    arena!("labs_octagon_b2b_02_p", "Roadblock"),
    arena!("labs_4v4_arena15_retro_p", "Sunset Dunes (Quads)"),
    arena!("hoopsstreet_p", "The Block"),
    arena!("throwbackstadium_p", "Throwback Stadium"),
    arena!("throwbackhockey_p", "Throwback Stadium (Snowy)"),
    arena!("neotokyo_p", "Tokyo Underpass"),
    arena!("labs_underpass_p", "Underpass"),
    arena!("labs_underpass_v0_p", "Underpass (Old)"),
    arena!("haunted_trainstation_p", "Urban Central (Haunted)"),
    arena!("labs_utopia_p", "Utopia Retro"),
];

pub(super) fn image(index: usize) -> egui::Image<'static> {
    egui::Image::new(ARENAS[index].image.clone())
}

pub(super) fn info(value: &str) -> (String, Option<usize>) {
    let value = value.trim();
    if super::super::is_vent(value) {
        return ("Vent".to_owned(), None);
    }
    let lower = value.to_ascii_lowercase();
    let key = match lower.as_str() {
        "hoops_dunkhouse" | "hoops_dunkhouse_p" => "hoopsstadium_p",
        "hoops_theblock" | "hoops_theblock_p" => "hoopsstreet_p",
        "estadio vida" | "ff_p" => "ff_dusk_p",
        "beckwith park (night)" => "park_night_p",
        "aquadome (salty shallows)" => "underwater_grs_p",
        "forbidden temple (fire and ice)" => "fni_stadium_p",
        "dfh stadium (anniversary)" => "stadium_10a_p",
        _ => &lower,
    };
    if let Some((index, arena)) = ARENAS.iter().enumerate().find(|(_, a)| {
        a.code == key || a.code.strip_suffix("_p") == Some(key) || a.name.eq_ignore_ascii_case(key)
    }) {
        return (arena.name.to_owned(), Some(index));
    }
    // Never label a different arena as the missing one.
    let title = match key {
        "paname_dusk_p" => "Parc de Paris",
        "uf_night_p" => "Futura Garden (Night)",
        "labs_4v4_arena15_eurostadium_night_p" => "Mannfield (Quads)",
        _ => value,
    };
    let base = title.split_once(" (").and_then(|(name, _)| {
        ARENAS
            .iter()
            .position(|a| a.name.eq_ignore_ascii_case(name))
    });
    (super::display_or_dash(title), base)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_art_for_local_codes_and_cloud_names() {
        for (i, a) in ARENAS.iter().enumerate() {
            assert_eq!(info(a.name).1, Some(i), "{}", a.name);
            assert_eq!(info(a.code).1, Some(i));
            let egui::ImageSource::Bytes { bytes, .. } = &a.image else {
                panic!("missing embedded preview")
            };
            let decoder = image::ImageReader::new(std::io::Cursor::new(bytes.as_ref()))
                .with_guessed_format()
                .unwrap();
            assert_eq!(decoder.into_dimensions().unwrap(), (512, 256));
        }
        assert_eq!(info("FF_Dusk_P"), info("Estadio Vida (Dusk)"));
        assert_eq!(info("hoopsStreet_p"), info("The Block"));
        assert_ne!(info("EuroStadium_Night_P").1, info("Mannfield").1);
        assert_eq!(info("uf_night_p").1, info("Futura Garden").1);
        assert_eq!(info("Workshop_P").1, None);
    }
}
