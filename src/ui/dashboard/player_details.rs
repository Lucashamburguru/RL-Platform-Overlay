use super::*;
pub(super) fn player_details_id() -> egui::Id {
    egui::Id::new("dashboard_player_details")
}

pub(super) fn player_details_open(ctx: &egui::Context, row: &DashboardPlayerRow) -> bool {
    ctx.data(|d| d.get_temp::<String>(player_details_id()))
        .is_some_and(|key| key == row.key)
}

pub(super) fn render_player_details(ui: &mut egui::Ui, row: &DashboardPlayerRow) {
    if !player_details_open(ui.ctx(), row) {
        return;
    }
    ui.push_id((&row.key, "details"), |ui| {
        egui::Frame::default()
            .fill(egui::Color32::from_rgb(20, 26, 34))
            .stroke(egui::Stroke::new(
                1.0_f32,
                team_color(row.team).gamma_multiply(0.4),
            ))
            .corner_radius(6)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 28.0).max(180.0));
                ui.weak("Player details");
                ui.heading(&row.name);
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::stats_api_parser::format_platform(&row.platform));
                    ui.separator();
                    ui.colored_label(
                        team_color(row.team),
                        match row.team {
                            0 => "Blue",
                            1 => "Orange",
                            _ => "Unknown team",
                        },
                    );
                    if row.is_local {
                        ui.strong("YOU");
                    }
                });
                ui.add_space(6.0);
                render_player_ranks(ui, row);
                ui.add_space(10.0);
                if let Some(history) = &row.history_summary {
                    ui.strong(format!("{} encounters", history.total_games()));
                    for (label, games, wins, losses) in [
                        (
                            "Together",
                            history.games_with,
                            history.wins_with,
                            history.losses_with,
                        ),
                        (
                            "Against",
                            history.games_against,
                            history.wins_against,
                            history.losses_against,
                        ),
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("{label}: {games} games"));
                            let total = u64::from(wins) + u64::from(losses);
                            if let Some(percent) =
                                (u64::from(wins) * 100 + total / 2).checked_div(total)
                            {
                                let color = if wins > losses {
                                    crate::ui::common::overlay_success_color()
                                } else if wins < losses {
                                    crate::ui::common::overlay_danger_color()
                                } else {
                                    crate::ui::common::overlay_text_color()
                                };
                                ui.colored_label(
                                    color,
                                    format!("{percent}% · {wins} wins / {losses} losses"),
                                );
                            } else {
                                ui.weak("No results recorded");
                            }
                        });
                    }
                    let last_seen = jiff::Timestamp::from_millisecond(history.last_seen_unix_ms)
                        .map(|date| {
                            date.to_zoned(jiff::tz::TimeZone::system())
                                .strftime("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|_| "—".into());
                    ui.weak(format!("Last seen {last_seen}"));
                } else if !row.is_local {
                    ui.weak("No encounter history recorded.");
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(url) = &row.tracker_url {
                        ui.hyperlink_to("Open Tracker profile ↗", url);
                    } else {
                        ui.weak("Tracker profile unavailable for this account.");
                    }
                    if ui.button("Copy name").clicked() {
                        ui.ctx().copy_text(row.name.clone());
                    }
                });
                if !row.primary_id.is_empty() {
                    ui.collapsing("Account", |ui| {
                        ui.label(&row.primary_id);
                    });
                }
            });
    });
}

fn render_player_ranks(ui: &mut egui::Ui, row: &DashboardPlayerRow) {
    ui.strong("Ranks by mode");
    if row.rank_lookup_failed {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            crate::ui::lobby_overlay::RANK_LOOKUP_FAILED,
        );
    }
    let Some(snapshot) = &row.rank_snapshot else {
        if !row.rank_lookup_failed {
            ui.weak("Rank data is not available yet.");
        }
        return;
    };
    if let Some(season) = snapshot.current_season {
        ui.weak(format!("Season {season}"));
    }
    let mut playlists: Vec<_> = snapshot.playlists.iter().collect();
    playlists.sort_by_key(|(id, playlist)| (playlist_sort_priority(**id, &playlist.name), **id));
    if playlists.is_empty() {
        ui.weak("No playlist ranks available.");
    } else {
        egui::Grid::new("player_playlist_ranks")
            .num_columns(4)
            .spacing([24.0, 7.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Mode", "Rank", "MMR", "Matches"] {
                    ui.weak(heading);
                }
                ui.end_row();
                for (id, playlist) in playlists {
                    let active = row.active_playlist == Some(*id);
                    let color = if active {
                        egui::Color32::from_rgb(110, 195, 245)
                    } else {
                        crate::ui::common::overlay_text_color()
                    };
                    let mode = compact_playlist_name(&playlist.name);
                    for text in [
                        if active {
                            format!("{mode} · Current")
                        } else {
                            mode
                        },
                        clean_rank_label(&playlist.tier_name),
                        playlist.rating.to_string(),
                        playlist
                            .matches
                            .map_or_else(|| "—".into(), |n| n.to_string()),
                    ] {
                        ui.label(egui::RichText::new(text).color(color));
                    }
                    ui.end_row();
                }
            });
    }
    if let Some(peak) = &snapshot.peak_rating {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(egui::Color32::from_rgb(235, 195, 110), "Recorded peak");
            ui.strong(format!(
                "{} · {} MMR",
                clean_rank_label(&peak.tier_name),
                peak.rating
            ));
            ui.label(compact_playlist_name(&peak.playlist_name));
            if let Some(season) = &peak.season {
                ui.weak(season);
            }
        });
    }
}

pub(super) fn render_rank(ui: &mut egui::Ui, row: &DashboardPlayerRow) {
    if row.is_bot {
        ui.label(
            egui::RichText::new("Bot player")
                .size(13.0)
                .color(egui::Color32::from_gray(145)),
        );
        return;
    }
    if row.rank_lookup_failed {
        ui.colored_label(ui.visuals().warn_fg_color, row.rank_label.as_str());
        return;
    }

    let rating = rank_rating_label(&row.rank_label, row.mmr);
    ui.horizontal(|ui| {
        if row.crowned {
            crate::ui::lobby_overlay::render_crown(ui, 16.0);
        }
        if let Some(icon) = crate::ui::lobby_overlay::rank_icon(&row.rank_label) {
            ui.add(
                egui::Image::new(icon)
                    .max_width(30.0)
                    .max_height(30.0)
                    .maintain_aspect_ratio(true),
            );
        }
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                ui.label(
                    egui::RichText::new(row.rank_label.as_str())
                        .size(14.0)
                        .strong()
                        .color(egui::Color32::from_rgb(224, 227, 234)),
                );
                ui.label(
                    egui::RichText::new(rating.as_str())
                        .size(14.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                );
            });
            if let Some(note) = &row.rank_note {
                ui.label(
                    egui::RichText::new(note)
                        .size(11.0)
                        .color(egui::Color32::from_gray(140)),
                );
            } else if let Some(matches) = row.matches_played {
                ui.label(
                    egui::RichText::new(format!("{matches} matches"))
                        .size(11.0)
                        .color(egui::Color32::from_gray(140)),
                );
            }
        });
    });
}

pub(super) fn rank_rating_label(rank: &str, mmr: Option<i32>) -> String {
    let Some(mmr) = mmr else {
        return "-".to_string();
    };
    if rank.trim().eq_ignore_ascii_case("unranked") {
        format!("MMR {mmr}")
    } else {
        format!("({mmr})")
    }
}

pub(super) fn render_local_mmr_list(ui: &mut egui::Ui, snapshot: &MmrSnapshot) {
    let mut playlists: Vec<_> = snapshot.playlists.iter().collect();
    playlists.sort_by_key(|(playlist_id, playlist)| {
        (
            playlist_sort_priority(**playlist_id, playlist.name.as_str()),
            **playlist_id,
        )
    });

    egui::Grid::new("dashboard_local_mmr")
        .num_columns(3)
        .spacing(egui::vec2(10.0, 6.0))
        .striped(true)
        .show(ui, |ui| {
            for (_playlist_id, playlist) in playlists.into_iter().take(7) {
                // Column 1: Rank Icon
                if let Some(icon) = crate::ui::lobby_overlay::rank_icon(&playlist.tier_name) {
                    ui.add(
                        egui::Image::new(icon)
                            .max_width(20.0)
                            .max_height(20.0)
                            .maintain_aspect_ratio(true),
                    );
                } else {
                    ui.label("");
                }

                // Column 2: Playlist Name
                ui.label(
                    egui::RichText::new(compact_playlist_name(&playlist.name))
                        .strong()
                        .color(egui::Color32::from_rgb(200, 205, 215)),
                );

                // Column 3: Tier Name & MMR
                ui.label(
                    egui::RichText::new(format!("{} ({})", playlist.tier_name, playlist.rating))
                        .color(egui::Color32::from_rgb(160, 165, 175)),
                );
                ui.end_row();
            }
        });
}
