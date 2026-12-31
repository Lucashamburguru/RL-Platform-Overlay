use super::*;
const SCOREBOARD_TEAM_NAME_MAX_CHARS: usize = 16;

pub(super) fn compact_scoreboard_team_name(name: &str) -> std::borrow::Cow<'_, str> {
    if name.chars().count() <= SCOREBOARD_TEAM_NAME_MAX_CHARS {
        return std::borrow::Cow::Borrowed(name);
    }

    let mut compact = String::new();
    compact.extend(name.chars().take(SCOREBOARD_TEAM_NAME_MAX_CHARS - 1));
    compact.push('…');
    std::borrow::Cow::Owned(compact)
}

fn render_scoreboard_team_badge(
    ui: &mut egui::Ui,
    name: &str,
    fill: egui::Color32,
) -> egui::Response {
    let compact_name = compact_scoreboard_team_name(name);
    egui::Frame::default()
        .fill(fill)
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(16, 9))
        .show(ui, |ui| {
            ui.add(egui::Label::new(
                egui::RichText::new(compact_name.as_ref())
                    .strong()
                    .size(15.0)
                    .color(egui::Color32::WHITE),
            ))
            .on_hover_text(name);
        })
        .response
}

pub(super) fn render_scoreboard_hud(ui: &mut egui::Ui, session: &crate::session::SessionState) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);

        let _ = render_scoreboard_team_badge(
            ui,
            session.team_name(0),
            egui::Color32::from_rgb(0, 110, 220),
        );

        // Blue Score Badge
        let blue_score_frame = egui::Frame::default()
            .fill(egui::Color32::from_rgb(18, 36, 68))
            .stroke(egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgb(0, 110, 220),
            ))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(18, 8));
        blue_score_frame.show(ui, |ui| {
            ui.label(
                egui::RichText::new(session.blue_score.to_string())
                    .strong()
                    .size(20.0)
                    .color(egui::Color32::from_rgb(230, 240, 255)),
            );
        });

        // VS divider
        ui.label(
            egui::RichText::new("VS")
                .strong()
                .size(15.0)
                .color(egui::Color32::from_gray(160)),
        );

        // Orange Score Badge
        let orange_score_frame = egui::Frame::default()
            .fill(egui::Color32::from_rgb(68, 36, 18))
            .stroke(egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgb(220, 100, 10),
            ))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(18, 8));
        orange_score_frame.show(ui, |ui| {
            ui.label(
                egui::RichText::new(session.orange_score.to_string())
                    .strong()
                    .size(20.0)
                    .color(egui::Color32::from_rgb(255, 240, 230)),
            );
        });

        let _ = render_scoreboard_team_badge(
            ui,
            session.team_name(1),
            egui::Color32::from_rgb(220, 100, 10),
        );
    });
}
