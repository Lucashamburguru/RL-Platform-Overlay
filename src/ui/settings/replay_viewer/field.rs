//! Project recorded 3D coordinates into a schematic arena.
use super::{
    Controls, Focus,
    clip::{Body, Clip, Court},
};
use eframe::egui::{self, Color32 as Color, Painter, Pos2, Rect, Shape, Stroke, vec2};

const BLUE: Color = Color::from_rgb(80, 181, 255);
const ORANGE: Color = Color::from_rgb(255, 158, 68);
const LINE: Color = Color::from_rgb(88, 134, 149);

// Sample symmetrically in replay time. Scrubbing and playback at any speed
// produce the same camera, without carrying momentum across a reset.
pub(super) fn tracked_position(clip: &Clip, body: &Body, time: f32) -> [f32; 3] {
    let mut center = body.position;
    for dt in [-0.08, -0.04, 0.04, 0.08] {
        let sample = time + dt;
        if sample < 0. || sample > clip.duration() {
            continue;
        }
        if let Some(other) = clip.at(sample).iter().find(|b| b.serial == body.serial)
            && (0..3).all(|i| (other.position[i] - body.position[i]).abs() < 650.)
        {
            for (i, v) in center.iter_mut().enumerate() {
                *v += (other.position[i] - body.position[i]) * 0.18;
            }
        }
    }
    center
}

fn place_label(labels: &mut Vec<Rect>, rect: Rect, pos: Pos2, gap: f32, size: egui::Vec2) -> Rect {
    let half = size.x * 0.5;
    let x = pos.x.max(rect.left() + half).min(rect.right() - half);
    let mut label = Rect::from_center_size(egui::pos2(x, pos.y - gap - size.y * 0.5), size);
    for _ in 0..4 {
        if label.top() < rect.top() {
            label = label.translate(vec2(0., pos.y + gap - label.top()));
        }
        if !labels.iter().any(|prior| prior.intersects(label)) {
            break;
        }
        let dir = if label.center().y > pos.y { 1. } else { -1. };
        label = label.translate(vec2(0., dir * (size.y + 1.)));
    }
    labels.push(label);
    label
}

pub(super) fn paint(p: &Painter, rect: Rect, controls: &Controls, clip: &Clip) {
    let mut bodies = clip.at(controls.time);
    let orbit = controls.orbit;
    let (s, c) = if orbit {
        controls.yaw.sin_cos()
    } else {
        (0., 1.)
    };
    let (up, tilt) = if orbit {
        controls.pitch.sin_cos()
    } else {
        (1., 0.)
    };
    let view = |[x, y, z]: [f32; 3]| {
        let near = x * c + y * s;
        let depth = near * tilt + z * up;
        let perspective = if orbit {
            19000. / (19000. - depth).max(5000.)
        } else {
            1.
        };
        (
            vec2(y * c - x * s, near * up - z * tilt) * perspective,
            depth,
        )
    };
    let mut bounds = Rect::NOTHING;
    let (width, length) = match clip.court {
        Court::Hoops => (COURT_X, COURT_Y),
        Court::Vent => (VENT_RADIUS, VENT_RADIUS),
        Court::Soccer => (4100., 5700.),
    };
    for x in [-width, width] {
        for y in [-length, length] {
            for z in [0., if orbit { 1200. } else { 0. }] {
                bounds.extend_with(view([x, y, z]).0.to_pos2());
            }
        }
    }
    bodies.sort_by(|a, b| view(a.position).1.total_cmp(&view(b.position).1));
    let ball = bodies.iter().find(|b| b.ball);
    let player = match controls.focus {
        Focus::Player(id) => bodies.iter().find(|b| !b.ball && b.player == Some(id)),
        _ => None,
    };
    let target = match controls.focus {
        Focus::Field => None,
        _ => player.or(ball),
    };
    let mut center = bounds.center().to_vec2();
    let mut scale = ((rect.width() - 24.) / bounds.width())
        .min((rect.height() - 26.) / bounds.height())
        .max(0.001)
        * if orbit { controls.zoom } else { 1. };
    if let Some(target) = target {
        center = view(tracked_position(clip, target, controls.time)).0;
        scale *= 2.2;
        if let (Some(_), Some(ball)) = (player, ball)
            && controls.include_ball
        {
            let delta = view(tracked_position(clip, ball, controls.time)).0 - center;
            center += delta * 0.5;
            // Leave room for names and for the smoothing offset.
            scale = scale
                .min(rect.width() * 0.78 / delta.x.abs().max(1.))
                .min(rect.height() * 0.70 / delta.y.abs().max(1.));
        }
    }
    let at = |v| rect.center() + (view(v).0 - center) * scale;
    p.rect_filled(rect, 8., Color::from_rgb(10, 19, 31));
    let line = |a, b, color, width| {
        p.line_segment([at(a), at(b)], Stroke::new(width, color));
    };
    match clip.court {
        Court::Hoops => hoops_court(p, &at, orbit, scale),
        Court::Vent => vent_court(p, &at),
        Court::Soccer => soccer_field(p, &at),
    }
    for body in &bodies {
        let [x, y, z] = body.position;
        let ground = at([x, y, 0.]);
        p.circle_filled(ground, 6., Color::from_black_alpha(100));
        if orbit && controls.guides && z > 0. {
            line(
                [x, y, 0.],
                body.position,
                Color::from_white_alpha((z * 0.13).min(65.) as u8),
                1.,
            );
        }
    }
    // End the trail at a respawn, a teleport or a gap in the recording.
    let end = clip.frames.partition_point(|f| f.time <= controls.time);
    for ball in bodies.iter().filter(|b| controls.trail && b.ball) {
        let mut previous = ball.position;
        let mut previous_time = controls.time;
        for frame in clip.frames[..end].iter().rev().take(36) {
            let age = controls.time - frame.time;
            if age > 0.65 || previous_time - frame.time >= 0.25 {
                break;
            }
            let Some(b) = frame.bodies.iter().find(|b| b.serial == ball.serial) else {
                break;
            };
            if (0..3).any(|i| (b.position[i] - previous[i]).abs() > 900.) {
                break;
            }
            line(
                previous,
                b.position,
                Color::from_white_alpha((170. * (1. - age / 0.65)) as u8),
                2.,
            );
            previous = b.position;
            previous_time = frame.time;
        }
    }
    let mut labels: Vec<Rect> = Vec::new();
    for body in &bodies {
        let pos = at(body.position);
        if !rect.expand(10.).contains(pos) {
            continue;
        }
        let r = (scale * 120.).clamp(5., 15.);
        if body.ball {
            p.circle_filled(pos, r + 4., Color::from_white_alpha(42));
            p.circle(pos, r, Color::WHITE, Stroke::new(1.5, Color::BLACK));
            p.circle_filled(pos + vec2(0.23, 0.24) * r, r * 0.4, Color::from_gray(144));
            continue;
        }
        let color = match body.team {
            Some(0) => BLUE,
            Some(1) => ORANGE,
            _ => Color::LIGHT_GRAY,
        };
        // Bound the projected marker, including perspective near the camera.
        let magnification = if orbit {
            19000. / (19000. - view(body.position).1).clamp(5000., 19000.)
        } else {
            1.
        };
        let car_size = (scale * 153.).clamp(5., 15.5 / magnification.min(3.));
        if player.is_some_and(|b| b.serial == body.serial) {
            p.circle_stroke(pos, car_size * 1.45 + 4., Stroke::new(2., Color::WHITE));
        }
        super::cars::paint(p, body, color, orbit, car_size / scale, |v| {
            let (offset, depth) = view(v);
            (rect.center() + (offset - center) * scale, depth)
        });
        let boost = body.boost.filter(|_| controls.boost_meters);
        let name = (controls.names && !body.name.is_empty()).then(|| {
            let text: String = body
                .name
                .chars()
                .filter(|c| !c.is_control())
                .take(18)
                .collect();
            p.layout_no_wrap(text, egui::FontId::proportional(11.), color)
        });
        if name.is_some() || boost.is_some() {
            let mut size = name.as_ref().map_or(vec2(0., 0.), |g| g.size()) + vec2(8., 4.);
            if boost.is_some() {
                size.x = size.x.max(44.);
                size.y += 6.;
            }
            let label = place_label(&mut labels, rect, pos, car_size * 1.75 + 4., size);
            p.rect_filled(label, 4., Color::from_black_alpha(210));
            if let Some(name) = name {
                p.galley(
                    egui::pos2(label.center().x - name.size().x * 0.5, label.top() + 2.),
                    name,
                    color,
                );
            }
            if let Some(amount) = boost {
                let mut bar = Rect::from_min_size(
                    label.left_bottom() + vec2(4., -7.),
                    vec2(label.width() - 8., 4.),
                );
                p.rect_filled(bar, 2., Color::from_rgb(62, 71, 87));
                if amount > 0 {
                    bar.set_width(bar.width() * f32::from(amount.min(100)) / 100.);
                    p.rect_filled(bar, 2., color);
                }
            }
        }
    }
    if controls.show_demos {
        let start = clip
            .markers
            .partition_point(|m| m.time <= controls.time - 1.4);
        for marker in clip.markers[start..]
            .iter()
            .take_while(|m| m.time <= controls.time)
            .take(64)
        {
            let pos = at(marker.position);
            if !rect.contains(pos) {
                continue;
            }
            let age = (controls.time - marker.time) / 1.4;
            let fade = ((1. - age) * 3.).clamp(0., 1.);
            let (text, tint) = if marker.respawn {
                ("RESPAWN", Color::from_rgb(92, 241, 195))
            } else {
                ("DEMO", Color::from_rgb(255, 117, 89))
            };
            let color = tint.gamma_multiply(fade);
            let radius = 10. + 18. * age;
            p.circle_stroke(pos, radius, Stroke::new(2., color));
            if !marker.respawn {
                for dy in [-5., 5.] {
                    let d = vec2(5., dy);
                    p.line_segment([pos - d, pos + d], Stroke::new(2., color));
                }
            }
            let galley = p.layout_no_wrap(text.into(), egui::FontId::proportional(10.), color);
            let label = place_label(&mut labels, rect, pos, 17., galley.size() + vec2(10., 4.));
            p.rect_filled(label, 4., Color::from_black_alpha(220).gamma_multiply(fade));
            p.galley(label.min + vec2(5., 2.), galley, color);
        }
    }
    if matches!(controls.focus, Focus::Player(_)) && player.is_none() {
        p.text(
            rect.right_top() + vec2(-9., 7.),
            egui::Align2::RIGHT_TOP,
            "Waiting for player",
            egui::FontId::proportional(12.),
            Color::WHITE,
        );
    }
    if orbit {
        p.text(
            Pos2::new(rect.left() + 9., rect.top() + 7.),
            egui::Align2::LEFT_TOP,
            "Drag to orbit",
            egui::FontId::proportional(11.),
            Color::LIGHT_GRAY,
        );
    }
}

// Inspect the generated triangles. A nearly edge-on car face must never
// generate a spike extending far beyond the vehicle's projected bounds.
#[cfg(test)]
pub(super) fn check_motion(clip: &Clip, times: impl Iterator<Item = f32>) {
    let ctx = egui::Context::default();
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(800., 440.));
    let mut worst = 0.0_f32;
    let mut bad = 0;
    let mut checked = 0;
    for (index, time) in times.enumerate() {
        let focus = match (index % 3, clip.players.first()) {
            (1, Some((id, _))) => Focus::Player(*id),
            (2, Some(_)) => Focus::Ball,
            _ => Focus::Field,
        };
        let controls = Controls {
            focus,
            time,
            orbit: true,
            names: false,
            playing: false,
            ..Default::default()
        };
        let output = crate::ui::review_renderer::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                paint(&ui.painter_at(rect), rect, &controls, clip);
            },
        );
        let shapes = output
            .shapes
            .iter()
            .filter(|s| match &s.shape {
                Shape::Path(path) => path.points.len() == 4,
                Shape::Mesh(_) => true,
                _ => false,
            })
            .cloned()
            .collect();
        let mut spike = false;
        for primitive in ctx.tessellate(shapes, 1.) {
            if let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive {
                for tri in mesh.indices.as_chunks::<3>().0 {
                    let [a, b, c] = [0, 1, 2].map(|i| mesh.vertices[tri[i] as usize].pos);
                    for edge in [a.distance(b), b.distance(c), c.distance(a)] {
                        checked += 1;
                        worst = worst.max(edge);
                        spike |= !edge.is_finite() || edge > 80.;
                    }
                }
            }
        }
        if spike {
            bad += 1;
        }
    }
    eprintln!("Car geometry: {checked} edges, longest {worst:.1} px, {bad} frames with spikes");
    assert!(checked > 0);
    assert_eq!(bad, 0);
}

#[test]
fn viewer_rotating_cars_stay_within_marker_bounds() {
    use super::clip::{Body, Sample};
    let frames = (0..180)
        .map(|i| {
            let (s, c) = (i as f32 * std::f32::consts::TAU / 180.).sin_cos();
            Sample {
                board: Default::default(),
                time: i as f32 / 30.,
                bodies: vec![Body {
                    style: super::cars::Style::from_id([23, 4284, 403, 22, 30, 24, 0][i % 7]),
                    serial: 1,
                    player: None,
                    ball: false,
                    boost: None,
                    position: [0., 0., 30.],
                    forward: [c, s, 0.],
                    up: [-s * s, c * s, c],
                    name: Default::default(),
                    team: Some(0),
                }],
            }
        })
        .collect();
    let clip = Clip {
        markers: vec![],
        court: Court::Soccer,
        frames,
        goals: vec![],
        players: vec![],
    };
    check_motion(&clip, clip.frames.iter().map(|f| f.time));
}

// Approximate flat-to-center distance from the outer car positions in Vent recordings.
const VENT_RADIUS: f32 = 5120.;

pub(in crate::ui::settings) fn vent_preview(p: &Painter, rect: Rect) {
    p.rect_filled(rect, 5., Color::from_rgb(11, 27, 43));
    let scale = rect.height().min(rect.width()) * 0.43 / VENT_RADIUS;
    let center = if rect.width() > 230. {
        rect.left_center() + vec2(rect.width() * 0.21, 0.)
    } else {
        rect.center()
    };
    vent_court(p, &|[x, y, _]| center + vec2(x, y) * scale);
}

fn vent_court(p: &Painter, at: &impl Fn([f32; 3]) -> Pos2) {
    let rim = Color::from_rgb(85, 219, 214);
    let ring = |radius: f32| {
        let d = radius * (std::f32::consts::SQRT_2 - 1.);
        [
            [radius, d],
            [d, radius],
            [-d, radius],
            [-radius, d],
            [-radius, -d],
            [-d, -radius],
            [d, -radius],
            [radius, -d],
        ]
        .map(|[x, y]| at([x, y, 0.]))
    };
    p.add(Shape::convex_polygon(
        ring(VENT_RADIUS).to_vec(),
        Color::from_rgb(27, 57, 73),
        Stroke::new(2., rim),
    ));
    let inner = ring(1200.);
    for (a, b) in inner.into_iter().zip(ring(VENT_RADIUS)) {
        p.line_segment([a, b], Stroke::new(1., Color::from_rgb(45, 90, 108)));
    }
    for radius in [4800., 3400., 1200.] {
        p.add(Shape::closed_line(
            ring(radius).to_vec(),
            Stroke::new(1., LINE),
        ));
    }
    p.add(Shape::convex_polygon(
        ring(760.).to_vec(),
        Color::from_rgb(11, 27, 43),
        Stroke::new(1.5, rim),
    ));
}

fn soccer_field(p: &Painter, at: &impl Fn([f32; 3]) -> Pos2) {
    let line = |a, b, color, width| {
        p.line_segment([at(a), at(b)], Stroke::new(width, color));
    };
    for (side, color, fill) in [
        (-1., BLUE, Color::from_rgb(18, 52, 73)),
        (1., ORANGE, Color::from_rgb(53, 48, 49)),
    ] {
        let y = 5120. * side;
        let half = [
            [-4096., 0., 0.],
            [-4096., y - 750. * side, 0.],
            [-3346., y, 0.],
            [3346., y, 0.],
            [4096., y - 750. * side, 0.],
            [4096., 0., 0.],
        ];
        p.add(Shape::convex_polygon(
            half.map(at).to_vec(),
            fill,
            Stroke::new(1.5, color),
        ));
        for i in 1..5 {
            let row = i as f32 * side * 960.;
            line(
                [-3850., row, 0.],
                [3850., row, 0.],
                Color::from_white_alpha(13),
                1.,
            );
        }
        for x in [-3000., -1500., 0., 1500., 3000.] {
            line([x, 0., 0.], [x, y, 0.], Color::from_white_alpha(13), 1.);
        }
        let back = y + side * 480.;
        line([-900., back, 640.], [900., back, 640.], color, 1.);
        for x in [-900., 900.] {
            line([x, back, 0.], [x, back, 640.], color, 1.);

            line([x, y, 0.], [x, y, 640.], color, 2.);
            line([x, y, 0.], [x, y + side * 480., 0.], color, 2.);
            line([x, y, 640.], [x, y + side * 480., 640.], color, 1.);
        }
        line([-900., y, 640.], [900., y, 640.], color, 2.5);
        line(
            [-900., y + side * 480., 0.],
            [900., y + side * 480., 0.],
            color,
            1.,
        );
        for x in [-1750., 1750.] {
            line([x, y, 0.], [x, y - side * 1100., 0.], LINE, 1.);
        }
        line(
            [-1750., y - side * 1100., 0.],
            [1750., y - side * 1100., 0.],
            LINE,
            1.,
        );
    }
    line([-4096., 0., 0.], [4096., 0., 0.], LINE, 1.5);
    let ring = (0..48)
        .map(|i| {
            let (x, y) = (i as f32 * std::f32::consts::TAU / 48.).sin_cos();
            at([x * 950., y * 950., 0.])
        })
        .collect();
    p.add(Shape::closed_line(ring, Stroke::new(1.5, LINE)));
}

// World-space court and rim dimensions from https://wiki.rlbot.org/v5/botmaking/hoops/
const COURT_X: f32 = 2966.67;
const COURT_Y: f32 = 3581.;
const RIM_Y: f32 = 2969.;
const RIM_Z: f32 = 364.;
const RADIUS: f32 = 655.;

fn hoops_court(p: &Painter, at: &impl Fn([f32; 3]) -> Pos2, orbit: bool, scale: f32) {
    let line = |a, b, color, width| {
        p.line_segment([at(a), at(b)], Stroke::new(width, color));
    };
    let stripe = Color::from_rgb(191, 165, 135);
    for (side, color, fill) in [
        (-1., BLUE, Color::from_rgb(44, 49, 62)),
        (1., ORANGE, Color::from_rgb(73, 49, 37)),
    ] {
        let y = side * COURT_Y;
        let corner_x = 5782. - COURT_Y;
        let corner_y = side * (5782. - COURT_X);
        let half = [
            [-COURT_X, 0., 0.],
            [-COURT_X, corner_y, 0.],
            [-corner_x, y, 0.],
            [corner_x, y, 0.],
            [COURT_X, corner_y, 0.],
            [COURT_X, 0., 0.],
        ];
        p.add(Shape::convex_polygon(
            half.map(at).to_vec(),
            fill,
            Stroke::new(1.5, color),
        ));
        for i in -9..=9 {
            let x = i as f32 * 300.;
            line(
                [x, 0., 0.],
                [x, side * COURT_Y.min(5782. - x.abs()), 0.],
                Color::from_white_alpha(12),
                1.,
            );
        }
        let arc = |radius: f32, center: f32, z: f32| {
            (0..=32)
                .map(|i| {
                    let (s, c) = (std::f32::consts::PI * i as f32 / 32.).sin_cos();
                    [radius * c, side * (center - radius * s), z]
                })
                .collect::<Vec<_>>()
        };
        p.add(Shape::line(
            arc(1820., RIM_Y, 0.).into_iter().map(at).collect(),
            Stroke::new(1.3, stripe),
        ));
        for x in [-1820., 1820.] {
            line([x, side * RIM_Y, 0.], [x, y, 0.], stripe, 1.3);
        }
        // The rim is a horizontal half-circle with straight rails back to the wall.
        let mut rim = arc(RADIUS, RIM_Y, RIM_Z);
        rim.insert(0, [RADIUS, y, RIM_Z]);
        rim.push([-RADIUS, y, RIM_Z]);
        let footprint: Vec<_> = rim.iter().map(|&[x, y, _]| at([x, y, 0.])).collect();

        p.add(Shape::convex_polygon(
            footprint,
            color.gamma_multiply(0.24),
            Stroke::NONE,
        ));
        if orbit {
            let net = Color::from_white_alpha(98);
            let mut weave = vec![rim[0]];
            for i in 1..5 {
                weave.push([RADIUS, y - side * (COURT_Y - RIM_Y) * i as f32 / 5., RIM_Z]);
            }
            weave.extend(rim[1..34].iter().step_by(2).copied());
            for i in 1..=5 {
                weave.push([
                    -RADIUS,
                    side * (RIM_Y + (COURT_Y - RIM_Y) * i as f32 / 5.),
                    RIM_Z,
                ]);
            }
            for pair in weave.windows(2) {
                for (top, [x, end, _]) in [(pair[0], pair[1]), (pair[1], pair[0])] {
                    line(
                        top,
                        [x * 0.84, side * RIM_Y + (end - side * RIM_Y) * 0.84, 30.],
                        net,
                        1.,
                    );
                }
            }
            // Backboard and shooter's square, drawn as separate segments to
            // avoid miter spikes when the camera sees the board edge-on.
            for (w, h, stroke) in [(880., 1120., 2.), (340., 765., 1.)] {
                let board = [
                    [-w, y, RIM_Z],
                    [w, y, RIM_Z],
                    [w, y, h],
                    [-w, y, h],
                    [-w, y, RIM_Z],
                ];
                for edge in board.windows(2) {
                    line(edge[0], edge[1], color, stroke);
                }
            }
        } else {
            line([-880., y, 0.], [880., y, 0.], color, 3.);
        }
        let rim_points: Vec<_> = rim.into_iter().map(at).collect();
        let width = (42. * scale).clamp(2., 5.);
        p.add(Shape::line(
            rim_points.clone(),
            Stroke::new(width + 2., Color::from_black_alpha(165)),
        ));
        p.add(Shape::line(rim_points, Stroke::new(width, color)));
    }
    line([-COURT_X, 0., 0.], [COURT_X, 0., 0.], stripe, 1.4);
    let center = (0..48)
        .map(|i| {
            let (s, c) = (std::f32::consts::TAU * i as f32 / 48.).sin_cos();
            at([530. * s, 530. * c, 0.])
        })
        .collect();
    p.add(Shape::closed_line(center, Stroke::new(1.3, stripe)));
}
