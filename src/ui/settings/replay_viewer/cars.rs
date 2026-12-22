//! Original low-poly replay markers in local forward, lateral and up coordinates.
use super::clip::Body;
use eframe::egui::{Color32 as Color, Mesh, Painter, Pos2, Shape};
use std::sync::LazyLock;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) enum Style {
    Buggy,
    Hatch,
    Coupe,
    Wedge,
    Van,
    Flat,
    #[default]
    Sport,
}

impl Style {
    // Body product IDs, not cosmetics or hitbox dimensions. Fennec and
    // Octane share a hitbox but need different silhouettes.
    // https://docs.rs/rlbot-rocketsim/latest/src/rlbot_rocketsim/body.rs.html
    pub(super) fn from_id(id: u32) -> Self {
        match id {
            23 => Self::Buggy,
            4284 => Self::Hatch,
            29 | 403 | 597 | 600 | 1018 | 1171 | 1286 | 1675 | 1689 | 1883 | 2070 | 2268 | 2298
            | 2666 | 2950 | 2951 | 3155 | 3156 | 3157 | 3265 | 3426 | 3875 | 3879 | 3880 | 4014
            | 4155 | 4367 | 4472 | 4473 | 4745 | 4770 | 4781 | 4861 | 4864 | 5709 | 5773 | 5823
            | 5858 | 5964 | 5979 | 6122 | 6244 | 6247 | 6260 | 6836 | 7211 | 7337 | 7338 | 7341
            | 7343 | 7415 | 7512 | 7532 | 7593 | 7772 | 8454 | 9053 | 9088 | 9089 | 9140 | 9388
            | 9894 | 10440 | 10441 | 10694 | 11016 | 11095 | 11315 | 11336 => Self::Coupe,
            22 | 1416 | 1894 | 1932 | 3031 | 3311 | 6243 | 6489 | 7651 | 7696 | 7890 | 7901
            | 8006 | 8360 | 8361 | 8565 | 8566 | 8669 | 9357 | 10697 | 10698 | 10817 | 10822
            | 11038 | 11394 | 11505 | 11800 => Self::Wedge,
            30 | 4780 | 7336 | 7477 | 7815 | 7979 | 10689 | 11098 | 11314 => Self::Van,
            24 | 803 | 1603 | 1691 | 1919 | 3594 | 3614 | 3622 | 4268 | 5265 | 7052 | 8524 => {
                Self::Flat
            }
            _ => Self::Sport,
        }
    }
}

type Point = [f32; 3];
#[derive(Clone, Copy)]
enum Finish {
    Paint(f32),
    Solid(Color),
}
use Finish::{Paint, Solid};
struct Face([Point; 4], Finish, bool);

const GLASS: Finish = Solid(Color::from_rgb(24, 51, 77));
const RUBBER: Finish = Solid(Color::from_rgb(12, 16, 24));
const ALLOY: Finish = Solid(Color::from_rgb(163, 189, 210));

fn model(style: Style) -> Vec<Face> {
    // Half-length, shoulder width, belt height, roof height, roof span,
    // windshield base, nose width and tire radius.
    let (l, w, b, h, rear, front, hood, nose, tire) = match style {
        Style::Buggy => (1.64, 0.72, 0.72, 1.31, -0.77, 0.05, 0.79, 0.48, 0.49),
        Style::Hatch => (1.77, 0.91, 0.79, 1.37, -1.35, 0.19, 0.89, 0.85, 0.39),
        Style::Coupe => (2.01, 0.92, 0.67, 1.08, -0.97, -0.09, 0.61, 0.84, 0.38),
        Style::Wedge => (2.06, 0.86, 0.64, 1.04, -1.25, 0.14, 1.08, 0.52, 0.37),
        Style::Van => (1.8, 0.96, 0.94, 1.67, -1.62, 0.79, 1.39, 0.91, 0.43),
        Style::Flat => (2.09, 1.01, 0.53, 0.92, -0.81, 0.04, 1.19, 0.87, 0.34),
        Style::Sport => (1.8, 0.84, 0.7, 1.19, -0.89, 0.18, 0.88, 0.69, 0.4),
    };
    let mut faces = Vec::new();
    let mut quad = |points, finish| faces.push(Face(points, finish, false));
    let mut outer_faces = Vec::new();
    // Sweep rectangular sections along the chassis. Subdivide the roof
    // and hood for painted stripes without coplanar overlays.
    let start = -l + if style == Style::Van { 0.03 } else { 0.18 };
    let roof_w = if matches!(style, Style::Hatch | Style::Van) {
        w * 0.91
    } else {
        w * 0.72
    };
    let nose_z = if matches!(style, Style::Wedge | Style::Flat) {
        0.32
    } else {
        b - 0.1
    };
    let sections = [
        (-l, w * 0.88, b),
        (start, w, b),
        (rear, roof_w, h),
        (front, roof_w, h),
        (hood, w, b),
        (l, nose, nose_z),
    ];
    for (i, pair) in sections.windows(2).enumerate() {
        let [(a, wa, za), (d, wd, zd)] = [pair[0], pair[1]];
        let glass = i == 1 || i == 3;
        for (lo, hi) in [(-1., -0.18), (-0.18, 0.18), (0.18, 1.)] {
            let finish = if glass {
                if i == 3 {
                    Solid(Color::from_rgb(58, 101, 134))
                } else {
                    GLASS
                }
            } else if lo == -0.18 && matches!(style, Style::Coupe | Style::Wedge | Style::Buggy) {
                Solid(Color::from_rgb(224, 239, 247))
            } else {
                Paint(1.08)
            };
            quad(
                [
                    [a, lo * wa, za],
                    [d, lo * wd, zd],
                    [d, hi * wd, zd],
                    [a, hi * wa, za],
                ],
                finish,
            );
        }
        for side in [-1., 1.] {
            let belt_a = if i == 0 || i == 4 { za } else { b };
            let belt_d = if i == 0 || i == 4 { zd } else { b };
            let a_w = if i == 0 || i == 4 { wa } else { w };
            let d_w = if i == 0 || i == 4 { wd } else { w };
            let mut panel = [
                [a, side * a_w, 0.14],
                [d, side * d_w, 0.14],
                [d, side * d_w, belt_d],
                [a, side * a_w, belt_a],
            ];
            if side > 0. {
                panel.reverse();
            }
            quad(panel, Paint(0.78));
            if (1..=3).contains(&i) {
                let mut window = [
                    [a, side * w, b],
                    [d, side * w, b],
                    [d, side * wd, zd],
                    [a, side * wa, za],
                ];
                if side > 0. {
                    window.reverse();
                }
                quad(window, if i == 1 { Paint(0.86) } else { GLASS });
            }
        }
    }
    quad(
        [
            [-l, -w * 0.88, 0.14],
            [-l, w * 0.88, 0.14],
            [l, nose, 0.14],
            [l, -nose, 0.14],
        ],
        RUBBER,
    );
    // Wrap the lights onto the hood so heading is readable from above.
    for side in [-1., 1.] {
        let y = side * nose * 0.69;
        let rear_y = side * w * 0.62;
        let rise = (b - nose_z) * 0.23 / (l - hood);
        quad(
            [
                [l - 0.23, y - 0.145, nose_z + rise + 0.025],
                [l, y - 0.145, nose_z + 0.025],
                [l, y + 0.145, nose_z + 0.025],
                [l - 0.23, y + 0.145, nose_z + rise + 0.025],
            ],
            Solid(Color::WHITE),
        );
        quad(
            [
                [-l, rear_y - 0.15, b + 0.02],
                [start, rear_y - 0.15, b + 0.02],
                [start, rear_y + 0.15, b + 0.02],
                [-l, rear_y + 0.15, b + 0.02],
            ],
            Solid(Color::from_rgb(255, 46, 68)),
        );
    }
    for (x, width, z, light) in [
        (l, nose, nose_z, Color::WHITE),
        (-l, w * 0.88, b, Color::from_rgb(255, 47, 55)),
    ] {
        for (a, d) in [(-1., -0.4), (-0.4, 0.4), (0.4, 1.)] {
            let mut end = [
                [x, a * width, 0.14],
                [x, d * width, 0.14],
                [x, d * width, z],
                [x, a * width, z],
            ];
            if x < 0. {
                end.reverse();
            }
            quad(end, if a == -0.4 { RUBBER } else { Solid(light) });
        }
    }
    if matches!(style, Style::Buggy | Style::Flat | Style::Wedge) {
        let z = if style == Style::Buggy { 1.37 } else { 1.06 };
        for y in [-0.52, 0.52] {
            let support = [[-l, y, b], [-l + 0.19, y, b], [-l + 0.19, y, z], [-l, y, z]];
            quad(support, RUBBER);
            let mut reverse = support;
            reverse.reverse();
            quad(reverse, RUBBER);
        }
        let wing = [
            [-l - 0.13, -1., z],
            [-l + 0.25, -1., z],
            [-l + 0.25, 1., z],
            [-l - 0.13, 1., z],
        ];
        quad(wing, Paint(1.2));
        let mut reverse = wing;
        reverse.reverse();
        quad(reverse, Paint(0.55));
    }
    for x in [-l * 0.67, l * 0.67] {
        for side in [-1., 1.] {
            let outer = w + if style == Style::Buggy { 0.38 } else { 0.21 };
            let wheel = |i: usize, r: f32, y: f32| {
                let (sin, cos) = (i as f32 * std::f32::consts::TAU / 12.).sin_cos();
                [x + cos * tire * r, side * y, tire * (1. + sin * r) - 0.09]
            };
            for i in 0..12 {
                let j = (i + 1) % 12;
                let mut tread = [
                    wheel(i, 1., outer),
                    wheel(j, 1., outer),
                    wheel(j, 1., outer - 0.36),
                    wheel(i, 1., outer - 0.36),
                ];
                let mut wall = [
                    wheel(i, 1., outer),
                    wheel(j, 1., outer),
                    wheel(j, 0.55, outer),
                    wheel(i, 0.55, outer),
                ];
                let mut hub = [
                    wheel(i, 0.55, outer),
                    wheel(j, 0.55, outer),
                    wheel(j, 0., outer),
                    wheel(i, 0., outer),
                ];
                if side > 0. {
                    wall.reverse();
                    hub.reverse();
                } else {
                    tread.reverse();
                }
                quad(
                    tread,
                    if i < 6 {
                        Solid(Color::from_rgb(37, 42, 52))
                    } else {
                        RUBBER
                    },
                );
                let mut inside = [
                    wheel(j, 1., outer - 0.36),
                    wheel(i, 1., outer - 0.36),
                    wheel(i, 0., outer - 0.36),
                    wheel(j, 0., outer - 0.36),
                ];
                if side > 0. {
                    inside.reverse();
                }
                quad(inside, RUBBER);
                outer_faces.push(Face(wall, RUBBER, true));
                outer_faces.push(Face(
                    hub,
                    if i % 3 == 0 { Paint(0.75) } else { ALLOY },
                    true,
                ));
            }
        }
    }
    faces.extend(outer_faces);
    faces
}

fn unit(v: Point, fallback: Point) -> Point {
    let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if length > 0.001 && length.is_finite() {
        v.map(|x| x / length)
    } else {
        fallback
    }
}
fn cross([a, b, c]: Point, [x, y, z]: Point) -> Point {
    [b * z - c * y, c * x - a * z, a * y - b * x]
}

pub(super) fn paint(
    p: &Painter,
    body: &Body,
    team: Color,
    orbit: bool,
    size: f32,
    project: impl Fn(Point) -> (Pos2, f32),
) {
    static MODELS: LazyLock<[Vec<Face>; 7]> = LazyLock::new(|| {
        [
            Style::Buggy,
            Style::Hatch,
            Style::Coupe,
            Style::Wedge,
            Style::Van,
            Style::Flat,
            Style::Sport,
        ]
        .map(model)
    });
    let [x, y, z] = body.forward;
    let forward = unit([x, y, if orbit { z } else { 0. }], [1., 0., 0.]);
    let right = unit(
        cross(forward, if orbit { body.up } else { [0., 0., 1.] }),
        [0., -1., 0.],
    );
    let up = cross(right, forward);
    let mut visible = Vec::with_capacity(240);
    for Face(points, finish, outer) in &MODELS[body.style as usize] {
        let mut depth = 0.;
        let corners = points.map(|[f, w, h]| {
            let (point, d) = project(std::array::from_fn(|i| {
                body.position[i] + size * (forward[i] * f + right[i] * w + up[i] * h)
            }));
            depth += d;
            point
        });
        let [a, b, c, d] = corners;
        let v = c - a;
        let u = d - b;
        if v.x * u.y - v.y * u.x > 0.001 {
            // Front-facing hub and tire caps are outside the entire chassis.
            // Sorting by centroid alone can hide them behind a long door.
            visible.push((if *outer { f32::MAX } else { depth }, corners, *finish));
        }
    }
    visible.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(visible.len() * 4);
    mesh.reserve_triangles(visible.len() * 2);
    // Direct triangles keep edge-on panels within their projected bounds.
    for (_, corners, finish) in visible {
        let color = match finish {
            Paint(k) => Color::from_rgb(
                (team.r() as f32 * k) as u8,
                (team.g() as f32 * k) as u8,
                (team.b() as f32 * k) as u8,
            ),
            Solid(c) => c,
        };
        let n = mesh.vertices.len() as u32;
        for pos in corners {
            mesh.colored_vertex(pos, color);
        }
        mesh.add_triangle(n, n + 1, n + 2);
        mesh.add_triangle(n, n + 2, n + 3);
    }
    p.add(Shape::mesh(mesh));
    if !orbit {
        let marker = |f: f32, w: f32| {
            project(std::array::from_fn(|i| {
                body.position[i] + size * (forward[i] * f + right[i] * w)
            }))
            .0
        };
        let tip = marker(2.39, 0.);
        for side in [-1., 1.] {
            p.line_segment(
                [marker(1.99, side * 0.46), tip],
                egui::Stroke::new(1.7, Color::WHITE),
            );
        }
    }
}

#[test]
fn viewer_car_lineup() {
    use eframe::egui::{self, pos2, vec2};
    let ctx = egui::Context::default();
    let size = [900., 400.];
    let mut renderer = crate::ui::review_renderer::ReviewRenderer::default();
    let output = crate::ui::review_renderer::run_ui(
        &ctx,
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            ..Default::default()
        },
        |ui| {
            let p = ui.painter();
            p.rect_filled(ui.max_rect(), 0., Color::from_rgb(11, 21, 36));
            for (i, (id, label)) in [
                (23, "Buggy"),
                (4284, "Hatchback"),
                (403, "Coupe"),
                (22, "Wedge"),
                (30, "Van"),
                (24, "Flat racer"),
            ]
            .into_iter()
            .enumerate()
            {
                let center = pos2(150. + 300. * (i % 3) as f32, 124. + 194. * (i / 3) as f32);
                let body = Body {
                    style: Style::from_id(id),
                    forward: [1., 0., 0.],
                    up: [0., 0., 1.],
                    position: [0.; 3],
                    serial: i,
                    player: Some(i),
                    team: None,
                    ball: false,
                    boost: None,
                    name: Default::default(),
                };
                let color = if i % 2 == 0 {
                    Color::from_rgb(75, 167, 255)
                } else {
                    Color::from_rgb(255, 146, 56)
                };
                paint(p, &body, color, true, 46., |[x, y, z]| {
                    let near = 0.5 * x - 0.866 * y;
                    (
                        center + vec2(0.866 * x + 0.5 * y, near * 0.5 - z * 0.866),
                        near * 0.866 + z * 0.5,
                    )
                });
                p.text(
                    center + vec2(0., 47.),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(16.),
                    Color::WHITE,
                );
            }
        },
    );
    assert_eq!(
        output
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, Shape::Mesh(_)))
            .count(),
        6
    );
    let path = std::env::var_os("RL_VIEWER_PREVIEW")
        .map(|dir| std::path::Path::new(&dir).join("lineup.png"));
    renderer.capture(&ctx, &output, size, path.as_deref());
}
