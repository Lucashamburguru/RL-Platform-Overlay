//! A separate, input-transparent layer-shell HUD. The eframe window continues to
//! own settings, layout editing, and the dashboard. All Wayland/EGL work lives
//! on one worker thread; only immutable app snapshots cross that boundary.
use std::{
    ffi::CString,
    num::NonZeroU32,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use eframe::{egui, egui_glow, glow};
use glutin::{
    config::ConfigTemplateBuilder,
    context::{ContextApi, ContextAttributesBuilder, PossiblyCurrentContext},
    display::{Display, DisplayApiPreference},
    prelude::*,
    surface::{Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface},
};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_layer, delegate_output, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{calloop::EventLoop, calloop_wayland_source::WaylandSource},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
};
use wayland_client::{
    Connection, Proxy, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_output, wl_surface},
};

use crate::state::{AppState, Config};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const FRAME_INTERVAL: Duration = Duration::from_millis(33);

pub(super) struct WaylandOverlay {
    ready: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl WaylandOverlay {
    pub(super) fn start(state: Arc<AppState>) -> Option<Self> {
        if !enabled(
            std::env::var_os("WAYLAND_DISPLAY").is_some(),
            std::env::var("RL_OVERLAY_WAYLAND_LAYER_SHELL")
                .ok()
                .as_deref(),
        ) {
            return None;
        }
        let ready = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_ready = ready.clone();
        let worker_stop = stop.clone();
        let worker = std::thread::Builder::new()
            .name("wayland-hud".into())
            .spawn(move || {
                if let Err(error) = run(&state, &worker_ready, &worker_stop) {
                    log::warn!(
                        "Wayland layer-shell HUD unavailable; using the ordinary window: {error}"
                    );
                }
                worker_ready.store(false, Ordering::Release);
                state.request_ui_repaint();
            })
            .map_err(|error| log::warn!("Could not start Wayland HUD worker: {error}"))
            .ok()?;
        Some(Self {
            ready,
            stop,
            worker: Some(worker),
        })
    }

    pub(super) fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
    }
}

impl Drop for WaylandOverlay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn enabled(has_display: bool, setting: Option<&str>) -> bool {
    has_display && setting != Some("0")
}

fn visible(state: &AppState, config: &Config) -> bool {
    state.flags.is_launched.load(Ordering::SeqCst)
        && !state.flags.is_settings_visible.load(Ordering::SeqCst)
        && !config.layout_mode
        && (!config.dashboard_enabled || config.dashboard_keep_overlay_enabled)
}

fn frame_due(ready: bool, last_lobby: bool, lobby: bool, elapsed: Duration) -> bool {
    ready && (last_lobby != lobby || elapsed >= FRAME_INTERVAL)
}

fn run(state: &Arc<AppState>, ready: &AtomicBool, stop: &AtomicBool) -> Result<(u64, u64)> {
    let connection = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init(&connection)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let shell = LayerShell::bind(&globals, &qh)?;
    let mut hud = Hud {
        gpu: None,
        layer: None,
        configured: None,
        scale: 1,
        frame_ready: true,
        closed: false,
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
    };
    queue.roundtrip(&mut hud)?;
    let output_name = std::env::var("RL_OVERLAY_WAYLAND_OUTPUT").ok();
    let output = if let Some(name) = output_name.as_deref() {
        Some(
            hud.outputs
                .outputs()
                .find(|output| {
                    hud.outputs
                        .info(output)
                        .is_some_and(|info| info.name.as_deref() == Some(name))
                })
                .ok_or("requested Wayland output was not found")?,
        )
    } else {
        None
    };
    let mut event_loop = EventLoop::try_new()?;
    WaylandSource::new(connection.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|error| format!("could not register Wayland event source: {error}"))?;
    let mut ctx = egui::Context::default();
    let mut notice = super::encounter_notice::EncounterNotice::default();
    let started = Instant::now();
    let mut last_frame = started.checked_sub(FRAME_INTERVAL).unwrap_or(started);
    let _wake = state.ui_repaint.bind_wayland_hud(event_loop.get_signal());
    let mut last_lobby = false;
    let mut frames = 0;
    let mut surfaces = 0;
    ready.store(true, Ordering::Release);
    state.request_ui_repaint();
    log::info!("Wayland layer-shell HUD available (overlay layer, no keyboard or pointer input).");

    while !stop.load(Ordering::Acquire) && !state.flags.should_exit.load(Ordering::SeqCst) {
        let wait = if hud.layer.is_some() { 16 } else { 100 };
        event_loop.dispatch(Duration::from_millis(wait), &mut hud)?;
        if hud.closed {
            return Err("compositor closed the layer-shell surface".into());
        }
        let config = state.system.config.load_full();
        if !visible(state, &config) {
            // Destroy instead of keeping a transparent fullscreen buffer mapped:
            // a stopped HUD should not keep forcing desktop composition.
            hud.gpu.take();
            hud.layer.take();
            hud.configured = None;
            continue;
        }
        if hud.layer.is_none() {
            // A new painter needs a fresh texture atlas after stop/start or
            // returning from settings; egui otherwise sends only texture deltas.
            ctx = egui::Context::default();
            egui_extras::install_image_loaders(&ctx);
            super::fonts::install_fallbacks(&ctx);
            ctx.set_visuals(egui::Visuals::dark());
            let surface = compositor.create_surface(&qh);
            let region = compositor.wl_compositor().create_region(&qh, ());
            surface.set_input_region(Some(&region)); // Empty region = pointer passthrough.
            region.destroy();
            let layer = shell.create_layer_surface(
                &qh,
                surface,
                Layer::Overlay,
                Some("rl-platform-overlay"),
                output.as_ref(),
            );
            layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
            layer.set_size(0, 0);
            layer.set_exclusive_zone(-1); // Cover the output, including panel areas.
            layer.set_keyboard_interactivity(KeyboardInteractivity::None);
            layer.commit(); // Initial commit must have no buffer.
            hud.scale = 1;
            hud.frame_ready = true;
            hud.layer = Some(layer);
            surfaces += 1;
            continue;
        }
        let Some(logical_size) = hud.configured else {
            continue;
        };
        let size = buffer_size(logical_size, hud.scale).ok_or("invalid Wayland HUD dimensions")?;
        let layer = hud.layer.as_ref().unwrap();
        if hud.gpu.is_none() {
            hud.gpu = Some(Gpu::new(&connection, layer.wl_surface(), size)?);
        }
        // Compare with the last presented frame so input during a pending
        // compositor callback still takes priority once that callback arrives.
        let lobby = state.flags.is_visible.load(Ordering::SeqCst);
        if !frame_due(hud.frame_ready, last_lobby, lobby, last_frame.elapsed()) {
            continue;
        }
        let gpu = hud.gpu.as_mut().unwrap();
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(logical_size[0] as f32, logical_size[1] as f32),
            )),
            time: Some(started.elapsed().as_secs_f64()),
            focused: false,
            ..Default::default()
        };
        if let Some(viewport) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            viewport.native_pixels_per_point = Some(hud.scale as f32);
        }
        let mut frame = ctx.run_ui(input, |_ui| {
            if lobby {
                super::lobby_overlay::render_overlay(&ctx, state);
                notice.render(&ctx, state);
                super::tournaments::reminder(&ctx, state);
            }
            if config.session_overlay_enabled
                && (!config.session_overlay_follow_lobby_hotkey || lobby)
            {
                super::session_hud::render_session_overlay(&ctx, state);
            }
            if config.show_teammate_boost {
                super::boost_hud::render_teammate_boost(&ctx, state);
            }
        });
        layer.wl_surface().set_buffer_scale(hud.scale);
        layer.wl_surface().frame(&qh, layer.wl_surface().clone());
        hud.frame_ready = false;
        gpu.paint(&ctx, &mut frame, size)?;
        last_lobby = lobby;
        frames += 1;
        last_frame = Instant::now();
    }
    log::info!("Wayland HUD stopped after {frames} frames on {surfaces} surfaces.");
    Ok((frames, surfaces))
}

fn buffer_size(logical: [u32; 2], scale: i32) -> Option<[u32; 2]> {
    let scale = u32::try_from(scale).ok().filter(|scale| *scale > 0)?;
    let width = logical[0].checked_mul(scale)?;
    let height = logical[1].checked_mul(scale)?;
    (width > 0 && height > 0 && width <= 16384 && height <= 16384).then_some([width, height])
}

// Field order ensures EGL resources are gone before the layer's wl_surface.
struct Hud {
    gpu: Option<Gpu>,
    layer: Option<LayerSurface>,
    configured: Option<[u32; 2]>,
    scale: i32,
    frame_ready: bool,
    closed: bool,
    registry: RegistryState,
    outputs: OutputState,
}

impl CompositorHandler for Hud {
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        scale: i32,
    ) {
        if self
            .layer
            .as_ref()
            .is_some_and(|layer| layer.wl_surface() == surface)
        {
            self.scale = scale.max(1);
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        if self
            .layer
            .as_ref()
            .is_some_and(|layer| layer.wl_surface() == surface)
        {
            self.frame_ready = true;
        }
    }
}

impl LayerShellHandler for Hud {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        if self.layer.as_ref() == Some(layer) {
            self.closed = true;
        }
    }
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        if self.layer.as_ref() == Some(layer) {
            self.configured = Some([configure.new_size.0, configure.new_size.1]);
            self.frame_ready = true;
        }
    }
}

impl OutputHandler for Hud {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}
impl ProvidesRegistryState for Hud {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}
delegate_compositor!(Hud);
delegate_layer!(Hud);
delegate_output!(Hud);
delegate_registry!(Hud);
wayland_client::delegate_noop!(Hud: ignore wayland_client::protocol::wl_region::WlRegion);

struct Gpu {
    painter: egui_glow::Painter,
    context: PossiblyCurrentContext,
    surface: Surface<WindowSurface>,
    size: [u32; 2],
    #[cfg(test)]
    frames: u32,
}

impl Gpu {
    fn new(
        connection: &Connection,
        surface: &wl_surface::WlSurface,
        size: [u32; 2],
    ) -> Result<Self> {
        let display_handle = RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
            NonNull::new(connection.backend().display_ptr().cast())
                .ok_or("null Wayland display")?,
        ));
        let window_handle = RawWindowHandle::Wayland(WaylandWindowHandle::new(
            NonNull::new(surface.id().as_ptr().cast()).ok_or("null Wayland surface")?,
        ));
        // SAFETY: the connection and wl_surface outlive Gpu; all EGL operations
        // and destruction occur on this same worker thread.
        let display = unsafe { Display::new(display_handle, DisplayApiPreference::Egl)? };
        let template = ConfigTemplateBuilder::new()
            .with_alpha_size(8)
            .with_transparency(true)
            .build();
        let config = unsafe { display.find_configs(template)? }
            .next()
            .ok_or("no transparent EGL config")?;
        let attributes = ContextAttributesBuilder::new().build(Some(window_handle));
        let fallback = ContextAttributesBuilder::new()
            .with_context_api(ContextApi::Gles(None))
            .build(Some(window_handle));
        let context = unsafe {
            display
                .create_context(&config, &attributes)
                .or_else(|_| display.create_context(&config, &fallback))?
        };
        let attributes = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            window_handle,
            NonZeroU32::new(size[0]).unwrap(),
            NonZeroU32::new(size[1]).unwrap(),
        );
        let surface = unsafe { display.create_window_surface(&config, &attributes)? };
        let context = context.make_current(&surface)?;
        // Frame callbacks pace drawing; never block shutdown on swap/vsync.
        surface.set_swap_interval(&context, SwapInterval::DontWait)?;
        let gl = unsafe {
            glow::Context::from_loader_function(|name| {
                display.get_proc_address(&CString::new(name).unwrap())
            })
        };
        let painter = egui_glow::Painter::new(Arc::new(gl), "", None, false)?;
        Ok(Self {
            painter,
            context,
            surface,
            size,
            #[cfg(test)]
            frames: 0,
        })
    }

    fn paint(
        &mut self,
        ctx: &egui::Context,
        frame: &mut egui::FullOutput,
        size: [u32; 2],
    ) -> Result<()> {
        if size != self.size {
            self.surface.resize(
                &self.context,
                NonZeroU32::new(size[0]).unwrap(),
                NonZeroU32::new(size[1]).unwrap(),
            );
            self.size = size;
        }
        self.painter.clear(size, [0.0; 4]);
        let primitives = ctx.tessellate(std::mem::take(&mut frame.shapes), frame.pixels_per_point);
        self.painter.paint_and_update_textures(
            size,
            frame.pixels_per_point,
            &primitives,
            &mut frame.textures_delta,
        );
        #[cfg(test)]
        {
            self.frames += 1;
            if self.frames == 3 {
                self.verify_framebuffer(size)?;
            }
        }
        self.surface.swap_buffers(&self.context)?;
        Ok(())
    }

    #[cfg(test)]
    fn verify_framebuffer(&self, size: [u32; 2]) -> Result<()> {
        use glow::HasContext;
        let mut pixels = vec![0; size[0] as usize * size[1] as usize * 4];
        // Read our own offscreen drawing, never other applications' contents.
        unsafe {
            self.painter.gl().read_pixels(
                0,
                0,
                size[0] as i32,
                size[1] as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
        }
        if !pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0) {
            return Err("HUD framebuffer contains no visible pixels".into());
        }
        if !pixels.as_chunks::<4>().0.contains(&[0; 4]) {
            return Err("HUD framebuffer has no transparent background".into());
        }
        if let Some(path) = std::env::var_os("RL_OVERLAY_WAYLAND_CAPTURE") {
            let image = image::RgbaImage::from_raw(size[0], size[1], pixels)
                .ok_or("invalid framebuffer size")?;
            image::imageops::flip_vertical(&image).save(path)?;
        }
        Ok(())
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.painter.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_requires_wayland_and_respects_disable_switch() {
        assert!(enabled(true, None));
        assert!(!enabled(true, Some("0")));
        assert!(!enabled(false, Some("1")));
    }

    #[test]
    fn hotkey_changes_bypass_frame_limit_but_wait_for_compositor() {
        for visible in [true, false] {
            assert!(frame_due(true, !visible, visible, Duration::ZERO));
            assert!(!frame_due(false, !visible, visible, FRAME_INTERVAL));
            assert!(!frame_due(true, visible, visible, Duration::ZERO));
            assert!(frame_due(true, visible, visible, FRAME_INTERVAL));
        }
    }

    #[test]
    fn physical_dimensions_validate_scale_and_bounds() {
        assert_eq!(buffer_size([1920, 1080], 2), Some([3840, 2160]));
        assert_eq!(buffer_size([0, 1080], 1), None);
        assert_eq!(buffer_size([1920, 1080], 0), None);
        assert_eq!(buffer_size([1920, 1080], -1), None);
        assert_eq!(buffer_size([u32::MAX, 1080], 2), None);
        assert_eq!(buffer_size([16384, 1080], 2), None);
    }

    #[test]
    fn hud_yields_to_settings_layout_and_dashboard_only_mode() {
        let state = AppState::new();
        let mut config = Config::default();
        assert!(!visible(&state, &config));
        state.flags.is_launched.store(true, Ordering::SeqCst);
        state
            .flags
            .is_settings_visible
            .store(false, Ordering::SeqCst);
        assert!(visible(&state, &config));
        state
            .flags
            .is_settings_visible
            .store(true, Ordering::SeqCst);
        assert!(!visible(&state, &config));
        state
            .flags
            .is_settings_visible
            .store(false, Ordering::SeqCst);
        config.layout_mode = true;
        assert!(!visible(&state, &config));
        config.layout_mode = false;
        config.dashboard_enabled = true;
        config.dashboard_keep_overlay_enabled = false;
        assert!(!visible(&state, &config));
        config.dashboard_keep_overlay_enabled = true;
        assert!(visible(&state, &config));
    }

    /// Uses isolated AppState test paths and sample panels, never a game install.
    #[test]
    #[ignore = "requires a live Wayland compositor with layer-shell and EGL"]
    fn live_layer_shell_smoke() {
        assert_eq!(
            std::env::var("RL_OVERLAY_WAYLAND_SMOKE").as_deref(),
            Ok("1")
        );
        let state = AppState::new();
        state.flags.is_launched.store(true, Ordering::SeqCst);
        state
            .flags
            .is_settings_visible
            .store(false, Ordering::SeqCst);
        state.flags.is_visible.store(true, Ordering::SeqCst);
        let ready = AtomicBool::new(false);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_secs(1));
                state
                    .flags
                    .is_settings_visible
                    .store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(300));
                state
                    .flags
                    .is_settings_visible
                    .store(false, Ordering::SeqCst);
                std::thread::sleep(Duration::from_secs(1));
                stop.store(true, Ordering::Release);
            });
            let (frames, surfaces) = run(&state, &ready, &stop).expect("live layer-shell HUD");
            assert!(ready.load(Ordering::Acquire));
            assert!(
                frames >= 4,
                "expected repeated EGL presentation, got {frames}"
            );
            assert_eq!(
                surfaces, 2,
                "settings must destroy and recreate the HUD surface"
            );
        });
    }
}
