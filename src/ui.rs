//! Interfaz (egui): pantalla de cámara y ajustes. Solo dibuja y junta acciones; la lógica vive
//! en `app.rs`.

use crate::app::{Action, App, Perm, ProParam, Screen, Shot};
use crate::camera::{self, val};
use crate::settings::{Capture, Flash, PhotoRes, Scene, Settings, VideoKind, VideoRes};
use crate::update::UpdState;
use crate::version;
use egui::{
    Align2, Color32, FontId, Id, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2,
    vec2,
};
use std::time::{Duration, Instant};

pub const GOLD: Color32 = Color32::from_rgb(232, 180, 76);
pub const WINE: Color32 = Color32::from_rgb(122, 30, 44);
pub const REC: Color32 = Color32::from_rgb(229, 57, 53);

pub fn setup_style(ctx: &egui::Context) {
    ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::new(1).expect("1"));
    ctx.all_styles_mut(|s| {
        s.visuals = egui::Visuals::dark();
        s.visuals.panel_fill = Color32::from_rgb(16, 13, 13);
        s.visuals.window_fill = Color32::from_rgb(24, 20, 20);
        s.visuals.extreme_bg_color = Color32::from_rgb(10, 8, 8);
        s.visuals.selection.bg_fill = GOLD.gamma_multiply(0.75);
        s.visuals.selection.stroke = Stroke::new(1.5_f32, GOLD);
        s.visuals.hyperlink_color = GOLD;
        s.visuals.widgets.inactive.corner_radius = 10.0.into();
        s.visuals.widgets.hovered.corner_radius = 10.0.into();
        s.visuals.widgets.active.corner_radius = 10.0.into();
        s.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(40, 34, 34);
        s.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(56, 46, 46);
        s.visuals.widgets.active.weak_bg_fill = WINE;
        s.spacing.item_spacing = vec2(10.0, 12.0);
        s.spacing.button_padding = vec2(14.0, 10.0);
        s.spacing.interact_size = vec2(44.0, 40.0);
        s.spacing.slider_width = 240.0;
        s.spacing.icon_width = 26.0;
        s.spacing.icon_spacing = 10.0;
        use egui::TextStyle::*;
        s.text_styles.insert(Body, FontId::proportional(17.0));
        s.text_styles.insert(Button, FontId::proportional(17.0));
        s.text_styles.insert(Heading, FontId::proportional(22.0));
        s.text_styles.insert(Small, FontId::proportional(13.0));
        s.text_styles.insert(Monospace, FontId::monospace(15.0));
    });
}

pub fn fmt_exposure(ns: i64) -> String {
    if ns <= 0 {
        return "—".into();
    }
    if ns >= 400_000_000 {
        format!("{:.1} s", ns as f64 / 1e9)
    } else {
        format!("1/{}", (1e9 / ns as f64).round() as i64)
    }
}

fn fmt_focus(d: f32) -> String {
    if d <= 0.05 {
        "∞".into()
    } else {
        let cm = 100.0 / d;
        if cm >= 100.0 { format!("{:.1} m", cm / 100.0) } else { format!("{cm:.0} cm") }
    }
}

fn fmt_ev(steps: i32, step: f32) -> String {
    let v = steps as f32 * step;
    if v.abs() < 0.05 { "0 EV".into() } else { format!("{v:+.1} EV") }
}

fn text_shadow(p: &egui::Painter, pos: Pos2, anchor: Align2, text: &str, size: f32, color: Color32) -> Rect {
    p.text(pos + vec2(1.0, 1.0), anchor, text, FontId::proportional(size), Color32::from_black_alpha(170));
    p.text(pos, anchor, text, FontId::proportional(size), color)
}

/// Botón redondo con ícono; regresa true al tocarlo.
fn round_button(
    ui: &mut Ui,
    id: &str,
    center: Pos2,
    radius: f32,
    label: &str,
    active: bool,
    enabled: bool,
) -> bool {
    let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0 + 8.0));
    let resp = ui.interact(rect, Id::new(id), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    let mut bg = if active { GOLD } else { Color32::from_black_alpha(115) };
    if resp.is_pointer_button_down_on() {
        bg = if active { GOLD.gamma_multiply(0.8) } else { Color32::from_white_alpha(60) };
    }
    p.circle_filled(center, radius, bg);
    let fg = if !enabled {
        Color32::from_gray(110)
    } else if active {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    p.text(center, Align2::CENTER_CENTER, label, FontId::proportional(radius * 0.95), fg);
    enabled && resp.clicked()
}

fn small_badge(ui: &Ui, center: Pos2, text: &str) {
    let p = ui.painter();
    let r = p.text(
        center + vec2(13.0, 13.0),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
    p.rect_filled(r.expand(3.0), 6.0, GOLD);
    p.text(
        center + vec2(13.0, 13.0),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(11.0),
        Color32::BLACK,
    );
}

fn arc(center: Pos2, radius: f32, from: f32, to: f32, stroke: Stroke) -> Shape {
    let n = 48;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = from + (to - from) * i as f32 / n as f32;
            center + vec2(a.cos(), a.sin()) * radius
        })
        .collect();
    Shape::line(pts, stroke)
}

pub fn draw(app: &mut App, ctx: &egui::Context) {
    match app.screen {
        Screen::Camera => camera_screen(app, ctx),
        Screen::Settings => settings_screen(app, ctx),
    }
}

// ====================================================================== Cámara

fn camera_screen(app: &mut App, ctx: &egui::Context) {
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        let lay = app.layout;
        let pr = lay.preview;
        let video = app.settings.capture == Capture::Video;
        let recording = app.is_recording();
        let busy = app.busy_capturing();
        let info = app.info().cloned();

        // --- Gestos sobre la vista previa (primero, para quedar debajo de los botones).
        let resp = ui.interact(pr, Id::new("vista"), Sense::click_and_drag());
        let multi = ui.input(|i| i.multi_touch());
        if let Some(mt) = multi {
            if (mt.zoom_delta - 1.0).abs() > 0.002 {
                app.actions.push(Action::ZoomMul(mt.zoom_delta));
            }
        } else if resp.long_touched() {
            if let Some(p) = resp.interact_pointer_pos() {
                let uv = ((p.x - pr.min.x) / pr.width(), (p.y - pr.min.y) / pr.height());
                app.actions.push(Action::LockAt(uv.0, uv.1));
            }
        } else if resp.clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let uv = ((p.x - pr.min.x) / pr.width(), (p.y - pr.min.y) / pr.height());
            let just_locked =
                app.focus.map(|f| f.locked && f.at.elapsed() < Duration::from_millis(900)).unwrap_or(false);
            if !just_locked {
                app.actions.push(Action::FocusAt(uv.0, uv.1));
            }
        }

        let painter = ui.painter().clone();

        // --- Ayudas visuales
        if app.settings.grid {
            let s = Stroke::new(1.0_f32, Color32::from_white_alpha(90));
            for k in 1..3 {
                let x = pr.min.x + pr.width() * k as f32 / 3.0;
                let y = pr.min.y + pr.height() * k as f32 / 3.0;
                painter.line_segment([pos2(x, pr.min.y), pos2(x, pr.max.y)], s);
                painter.line_segment([pos2(pr.min.x, y), pos2(pr.max.x, y)], s);
            }
        }
        if app.settings.level && !app.sensors.motion.flat.load(std::sync::atomic::Ordering::Relaxed) {
            let tilt = app.sensors.motion.tilt();
            if tilt.abs() < 30.0 {
                let snapped = app.sensors.motion.snapped.load(std::sync::atomic::Ordering::Relaxed) as f32;
                let level = tilt.abs() < 1.0;
                let col = if level { GOLD } else { Color32::from_white_alpha(200) };
                let c = pr.center();
                let a = (snapped + tilt).to_radians();
                let dir = vec2(a.cos(), -a.sin());
                painter.line_segment([c - dir * 60.0, c + dir * 60.0], Stroke::new(2.0_f32, col));
                let r = snapped.to_radians();
                let rd = vec2(r.cos(), -r.sin());
                for sgn in [-1.0f32, 1.0] {
                    let base = c + rd * 78.0 * sgn;
                    painter.line_segment([base, base + rd * 14.0 * sgn], Stroke::new(2.0_f32, col));
                }
            }
        }
        if app.settings.histogram && app.analysis.valid {
            let hr = Rect::from_min_size(pr.min + vec2(10.0, 10.0), vec2(112.0, 46.0));
            painter.rect_filled(hr, 6.0, Color32::from_black_alpha(120));
            let bw = hr.width() / app.analysis.hist.len() as f32;
            for (i, v) in app.analysis.hist.iter().enumerate() {
                let h = v.sqrt() * (hr.height() - 6.0);
                let x = hr.min.x + i as f32 * bw;
                painter.rect_filled(
                    Rect::from_min_max(pos2(x, hr.max.y - 3.0 - h), pos2(x + bw, hr.max.y - 3.0)),
                    0.0,
                    Color32::from_white_alpha(190),
                );
            }
        }

        // --- Enfoque por toque + exposición
        if let (Some(f), Some(info)) = (app.focus, info.as_ref()) {
            let c = pos2(pr.min.x + f.uv.0 * pr.width(), pr.min.y + f.uv.1 * pr.height());
            let live = app.live();
            let focused =
                matches!(live.af_state, val::AF_STATE_FOCUSED_LOCKED | val::AF_STATE_PASSIVE_FOCUSED);
            let col = if f.locked || focused { GOLD } else { Color32::WHITE };
            let t = f.at.elapsed().as_secs_f32();
            let size = 74.0 - 12.0 * (t * 6.0).min(1.0);
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(size)),
                4.0,
                Stroke::new(2.0_f32, col),
                StrokeKind::Middle,
            );
            if f.locked {
                text_shadow(
                    &painter,
                    c + vec2(0.0, -size / 2.0 - 12.0),
                    Align2::CENTER_CENTER,
                    "🔒 AE/AF",
                    13.0,
                    GOLD,
                );
            }
            // Barra de exposición bajo el cuadro (si la exposición es automática).
            let auto_exposure = app.settings.scene != Scene::Moon
                && !(app.settings.scene == Scene::Pro && app.pro.manual.is_some());
            if auto_exposure && info.ae_comp.1 > info.ae_comp.0 && f.at.elapsed() < Duration::from_secs(6) {
                let w = 190.0;
                let y = (c.y + size / 2.0 + 26.0).min(lay.overlay_bottom - 60.0);
                let x0 = (c.x - w / 2.0).clamp(pr.min.x + 10.0, pr.max.x - w - 10.0);
                let track = Rect::from_min_size(pos2(x0, y - 16.0), vec2(w, 32.0));
                let r = ui.interact(track, Id::new("ev"), Sense::click_and_drag());
                let (lo, hi) = info.ae_comp;
                if (r.dragged() || r.clicked())
                    && let Some(p) = r.interact_pointer_pos()
                {
                    let k = ((p.x - track.min.x) / w).clamp(0.0, 1.0);
                    app.actions.push(Action::SetEv(lo + ((hi - lo) as f32 * k).round() as i32));
                }
                painter.line_segment(
                    [pos2(x0, y), pos2(x0 + w, y)],
                    Stroke::new(2.0_f32, Color32::from_white_alpha(150)),
                );
                let k = (app.ev - lo) as f32 / (hi - lo) as f32;
                let knob = pos2(x0 + k * w, y);
                painter.circle_filled(knob, 9.0, GOLD);
                text_shadow(
                    &painter,
                    knob + vec2(0.0, 20.0),
                    Align2::CENTER_CENTER,
                    &format!("☀ {}", fmt_ev(app.ev, info.ae_step)),
                    13.0,
                    Color32::WHITE,
                );
            }
        }

        // --- Datos de exposición
        if let Some(info) = info.as_ref() {
            let live = app.live();
            if live.iso > 0 {
                let mut s = format!(
                    "ISO {}   {}   f/{:.2}",
                    live.iso,
                    fmt_exposure(live.exposure_ns),
                    if live.aperture > 0.0 { live.aperture } else { info.aperture }
                );
                if matches!(app.settings.scene, Scene::Insects | Scene::Pro) && info.min_focus > 0.0 {
                    s.push_str(&format!("   ⌖ {}", fmt_focus(live.focus_dist)));
                }
                let y = if app.settings.scene == Scene::Pro {
                    lay.overlay_bottom - 160.0
                } else {
                    lay.overlay_bottom - 56.0
                };
                text_shadow(
                    &painter,
                    pos2(pr.min.x + 10.0, y),
                    Align2::LEFT_BOTTOM,
                    &s,
                    12.5,
                    Color32::from_white_alpha(220),
                );
            }
        }

        // --- Zoom y lentes
        if let Some(info) = info.as_ref() {
            zoom_chips(app, ui, info, pr);
        }

        // --- Pista de escena / sugerencia
        let hint = app.settings.scene.hint(app.settings.capture);
        if let Some(t) = app.hint_at
            && t.elapsed() < Duration::from_secs(5)
            && !hint.is_empty()
        {
            let r = Rect::from_min_size(pr.min + vec2(12.0, 64.0), vec2(pr.width() - 24.0, 10.0));
            let galley = painter.layout(
                hint.to_string(),
                FontId::proportional(14.0),
                Color32::WHITE,
                r.width() - 20.0,
            );
            let bg = Rect::from_min_size(r.min, galley.size() + vec2(20.0, 14.0));
            painter.rect_filled(bg, 10.0, Color32::from_black_alpha(150));
            painter.galley(bg.min + vec2(10.0, 7.0), galley, Color32::WHITE);
        }
        if let Some((s, since)) = app.suggestion
            && since.elapsed() > Duration::from_millis(1500)
            && !busy
            && !recording
        {
            let label = format!("{}  ¿Modo {}?", s.icon(), s.label());
            let c = pos2(pr.center().x, pr.min.y + 30.0);
            let r = Rect::from_center_size(c, vec2(210.0, 38.0));
            let resp = ui.interact(r, Id::new("sugerencia"), Sense::click());
            painter.rect_filled(r, 19.0, Color32::from_black_alpha(170));
            painter.rect_stroke(r, 19.0, Stroke::new(1.5_f32, GOLD), StrokeKind::Inside);
            painter.text(c - vec2(14.0, 0.0), Align2::CENTER_CENTER, label, FontId::proportional(15.0), GOLD);
            let xr = Rect::from_center_size(pos2(r.max.x - 20.0, c.y), Vec2::splat(34.0));
            let xresp = ui.interact(xr, Id::new("sugerencia_x"), Sense::click());
            painter.text(
                xr.center(),
                Align2::CENTER_CENTER,
                "✖",
                FontId::proportional(14.0),
                Color32::from_gray(200),
            );
            if xresp.clicked() {
                app.actions.push(Action::DismissSuggestion(s));
            } else if resp.clicked() {
                app.actions.push(Action::AcceptSuggestion(s));
            }
        }

        // --- Estados de disparo
        match app.shot {
            Shot::Countdown { until, .. } => {
                let left = until.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as i32;
                text_shadow(
                    &painter,
                    pr.center(),
                    Align2::CENTER_CENTER,
                    &left.max(1).to_string(),
                    96.0,
                    Color32::WHITE,
                );
            }
            Shot::Stacking { done, total, .. } => {
                let c = pr.center();
                painter.circle_filled(c, 62.0, Color32::from_black_alpha(140));
                painter.add(arc(
                    c,
                    52.0,
                    0.0,
                    std::f32::consts::TAU,
                    Stroke::new(5.0_f32, Color32::from_white_alpha(50)),
                ));
                let k = done as f32 / total.max(1) as f32;
                let start = -std::f32::consts::FRAC_PI_2;
                painter.add(arc(
                    c,
                    52.0,
                    start,
                    start + std::f32::consts::TAU * k,
                    Stroke::new(5.0_f32, GOLD),
                ));
                let (title, sub) = if done < total {
                    (format!("{done}/{total}"), "No muevas el celular")
                } else {
                    ("···".to_string(), "Procesando")
                };
                painter.text(
                    c - vec2(0.0, 6.0),
                    Align2::CENTER_CENTER,
                    title,
                    FontId::proportional(24.0),
                    Color32::WHITE,
                );
                painter.text(
                    c + vec2(0.0, 18.0),
                    Align2::CENTER_CENTER,
                    sub,
                    FontId::proportional(11.0),
                    Color32::from_gray(210),
                );
                ctx.request_repaint();
            }
            _ => {}
        }
        if let Some(t) = app.flash_at {
            let e = t.elapsed().as_secs_f32();
            if e < 0.18 {
                painter.rect_filled(pr, 0.0, Color32::from_white_alpha(((1.0 - e / 0.18) * 170.0) as u8));
                ctx.request_repaint();
            }
        }

        // --- Grabando
        if let Some(r) = app.rec.as_ref() {
            let el = r.elapsed().as_secs();
            let mb = r.ctl.bytes.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1_048_576.0;
            let mut label = format!("{:02}:{:02}   {:.1} MB", el / 60, el % 60, mb);
            if r.cfg.kind != VideoKind::Normal {
                let o = r.output_duration().as_secs();
                label.push_str(&format!("   → {}:{:02}", o / 60, o % 60));
            }
            if r.is_paused() {
                label.push_str("   EN PAUSA");
            }
            if app.rec_finishing {
                label = "Guardando video…".into();
            }
            let c = pos2(pr.center().x, lay.top_bar.center().y);
            let rect = Rect::from_center_size(c, vec2(250.0, 34.0));
            painter.rect_filled(rect, 17.0, Color32::from_black_alpha(150));
            let blink = (app.start.elapsed().as_millis() / 500).is_multiple_of(2) || r.is_paused();
            if blink {
                painter.circle_filled(rect.min + vec2(18.0, 17.0), 6.0, REC);
            }
            painter.text(
                c + vec2(8.0, 0.0),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(15.0),
                Color32::WHITE,
            );
        }

        // --- Barra superior
        if !recording {
            top_bar(app, ui, video);
        }

        // --- Panel Pro
        if app.settings.scene == Scene::Pro
            && let Some(info) = info.as_ref()
        {
            pro_panel(app, ui, info, pr);
        }

        // --- Escenas y modo
        scene_row(app, ui, recording || busy);
        mode_row(app, ui, recording || busy);

        // --- Botones de abajo
        bottom_controls(app, ui, video, recording);

        // --- Mensajes de estado (permiso / cámara)
        status_overlay(app, ui);

        // --- Avisos cortos
        if let Some((msg, t)) = app.toasts.last()
            && t.elapsed() < Duration::from_millis(2800)
        {
            let y = lay.overlay_bottom - 84.0;
            let galley = painter.layout(
                msg.clone(),
                FontId::proportional(15.0),
                Color32::WHITE,
                lay.safe.width() - 60.0,
            );
            let r = Rect::from_center_size(pos2(lay.safe.center().x, y), galley.size() + vec2(28.0, 16.0));
            painter.rect_filled(r, 14.0, Color32::from_rgba_premultiplied(20, 16, 16, 225));
            painter.galley(r.min + vec2(14.0, 8.0), galley, Color32::WHITE);
        }
    });
}

fn top_bar(app: &mut App, ui: &mut Ui, video: bool) {
    let r = app.layout.top_bar;
    let y = r.center().y;
    let n = 5.0;
    let step = r.width() / n;
    let x = |i: f32| r.min.x + step * (i + 0.5);
    let rad = 19.0;
    if video {
        let torch = app.settings.flash == Flash::Torch;
        if round_button(ui, "linterna", pos2(x(0.0), y), rad, "🔦", torch, true) {
            app.actions.push(Action::CycleFlash);
        }
        let kind_icon = match app.settings.video_kind {
            VideoKind::Normal => "🎥",
            VideoKind::Timelapse => "🎞",
            VideoKind::SlowMo => "🐢",
        };
        if round_button(
            ui,
            "tipo_video",
            pos2(x(1.0), y),
            rad,
            kind_icon,
            app.settings.video_kind != VideoKind::Normal,
            true,
        ) {
            app.actions.push(Action::CycleVideoKind);
        }
        if app.settings.video_kind == VideoKind::Timelapse {
            small_badge(ui, pos2(x(1.0), y), &format!("×{}", app.settings.timelapse_factor));
        }
        // Resolución y cuadros por segundo.
        let fps = app.info().map(|i| app.record_fps(i)).unwrap_or(30);
        let label = format!("{} {}", app.settings.video_res.label(), fps);
        let rr = Rect::from_center_size(pos2(x(2.0), y), vec2(step - 6.0, 34.0));
        let resp = ui.interact(rr, Id::new("res"), Sense::click());
        ui.painter().rect_filled(rr, 17.0, Color32::from_black_alpha(115));
        ui.painter().text(
            rr.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.0),
            Color32::WHITE,
        );
        if resp.clicked() {
            app.actions.push(Action::CycleVideoRes);
        }
        let audio_ok = app.settings.video_kind == VideoKind::Normal;
        let mic = if app.settings.audio && audio_ok { "🎤" } else { "🔇" };
        if round_button(ui, "audio", pos2(x(3.0), y), rad, mic, false, audio_ok) {
            app.actions.push(Action::ToggleAudio);
        }
    } else {
        let (icon, badge) = match app.settings.flash {
            Flash::Off => ("⚡", "no"),
            Flash::Auto => ("⚡", "A"),
            Flash::On => ("⚡", "sí"),
            Flash::Torch => ("🔦", ""),
        };
        let has_flash = app.info().map(|i| i.flash).unwrap_or(false);
        if round_button(ui, "flash", pos2(x(0.0), y), rad, icon, app.settings.flash != Flash::Off, has_flash)
        {
            app.actions.push(Action::CycleFlash);
        }
        if has_flash && !badge.is_empty() {
            small_badge(ui, pos2(x(0.0), y), badge);
        }
        if round_button(ui, "timer", pos2(x(1.0), y), rad, "⏱", app.settings.timer_s > 0, true) {
            app.actions.push(Action::CycleTimer);
        }
        if app.settings.timer_s > 0 {
            small_badge(ui, pos2(x(1.0), y), &format!("{}s", app.settings.timer_s));
        }
        if round_button(ui, "grid", pos2(x(2.0), y), rad, "⊞", app.settings.grid, true) {
            app.actions.push(Action::ToggleGrid);
        }
        let hdr = match app.settings.scene {
            Scene::Night | Scene::Sunset | Scene::Moon => "★",
            _ => "",
        };
        if !hdr.is_empty() {
            let c = pos2(x(3.0), y);
            ui.painter().text(c, Align2::CENTER_CENTER, "★ Apilado", FontId::proportional(13.0), GOLD);
        }
    }
    let update_ready = matches!(app.updater.get(), UpdState::Available(_) | UpdState::Ready { .. });
    if round_button(ui, "ajustes", pos2(x(4.0), y), rad, "⚙", false, true) {
        app.actions.push(Action::OpenSettings);
    }
    if update_ready {
        ui.painter().circle_filled(pos2(x(4.0) + 14.0, y - 14.0), 5.0, GOLD);
    }
}

fn zoom_chips(app: &mut App, ui: &mut Ui, info: &camera::CamInfo, pr: Rect) {
    let Some(main) = app.main_index() else { return };
    let current = app.cam.as_ref().and_then(|c| c.current()).unwrap_or(main);
    let lenses = if app.is_recording() {
        Vec::new()
    } else {
        app.cam.as_ref().map(|c| c.lens_options(main)).unwrap_or_default()
    };
    // (etiqueta, cámara, zoom dentro de esa cámara, factor equivalente)
    let mut chips: Vec<(String, Option<usize>, f32, f32)> = Vec::new();
    let cur_factor = lenses.iter().find(|l| l.0 == current).map(|l| l.1).unwrap_or(1.0);
    for (idx, f) in &lenses {
        if *f < 1.0 {
            chips.push((format!("{:.1}", f), Some(*idx), 1.0, *f));
        }
    }
    let main_info = app.cam.as_ref().and_then(|c| c.cams.get(main)).cloned();
    if let Some(m) = main_info.as_ref() {
        if m.zoom.0 < 0.95 && current == main {
            chips.push((format!("{:.1}", m.zoom.0), None, m.zoom.0, m.zoom.0));
        }
        for z in [1.0f32, 2.0, 5.0, 10.0] {
            if z <= m.zoom.1 + 0.01 {
                chips.push((format!("{}", z as i32), None, z, z));
            }
        }
    }
    for (idx, f) in &lenses {
        if *f > 1.0 {
            chips.push((format!("{:.0}", f), Some(*idx), 1.0, *f));
        }
    }
    if chips.len() < 2 {
        return;
    }
    let eff = cur_factor * app.zoom;
    let best = chips
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1.3 - eff).abs().total_cmp(&(b.1.3 - eff).abs()))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let n = chips.len() as f32;
    let w = 44.0;
    let total = n * w + (n - 1.0) * 6.0;
    let y = app.layout.overlay_bottom - 26.0;
    let mut x = pr.center().x - total / 2.0 + w / 2.0;
    let _ = info;
    for (i, (label, idx, z, _f)) in chips.iter().enumerate() {
        let c = pos2(x, y);
        let active = i == best;
        let r = Rect::from_center_size(c, vec2(w, 34.0));
        let resp = ui.interact(r, Id::new(("zoom", i)), Sense::click());
        let p = ui.painter();
        p.circle_filled(
            c,
            if active { 19.0 } else { 16.0 },
            Color32::from_black_alpha(if active { 170 } else { 120 }),
        );
        let text = if active && (eff - chips[i].3).abs() > 0.05 {
            format!("{eff:.1}×")
        } else if active {
            format!("{label}×")
        } else {
            label.clone()
        };
        p.text(
            c,
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(if active { 14.0 } else { 13.0 }),
            if active { GOLD } else { Color32::WHITE },
        );
        if resp.clicked() {
            let target_idx = idx.or(Some(main)).filter(|i| *i != main);
            app.actions.push(Action::Lens(target_idx, *z));
        }
        x += w + 6.0;
    }
}

fn scene_row(app: &mut App, ui: &mut Ui, locked: bool) {
    let r = app.layout.scenes;
    let n = Scene::ALL.len() as f32;
    let cw = r.width() / n;
    for (i, s) in Scene::ALL.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(r.min.x + cw * i as f32, r.min.y), vec2(cw, r.height()));
        let selected = app.settings.scene == *s;
        let resp =
            ui.interact(cell, Id::new(("escena", i)), if locked { Sense::hover() } else { Sense::click() });
        let p = ui.painter();
        let col = if selected {
            GOLD
        } else if locked {
            Color32::from_gray(100)
        } else {
            Color32::from_gray(225)
        };
        if selected {
            p.rect_filled(
                cell.shrink2(vec2(3.0, 2.0)),
                14.0,
                Color32::from_rgba_premultiplied(60, 45, 20, 170),
            );
        }
        p.text(
            cell.center() - vec2(0.0, 10.0),
            Align2::CENTER_CENTER,
            s.icon(),
            FontId::proportional(21.0),
            col,
        );
        p.text(
            cell.center() + vec2(0.0, 16.0),
            Align2::CENTER_CENTER,
            s.label(),
            FontId::proportional(12.0),
            col,
        );
        if resp.clicked() && !selected {
            app.actions.push(Action::SetScene(*s));
        }
    }
}

fn mode_row(app: &mut App, ui: &mut Ui, locked: bool) {
    let r = app.layout.modes;
    let c = r.center();
    for (i, (cap, label)) in [(Capture::Photo, "FOTO"), (Capture::Video, "VIDEO")].iter().enumerate() {
        let x = c.x + if i == 0 { -55.0 } else { 55.0 };
        let cell = Rect::from_center_size(pos2(x, c.y), vec2(100.0, r.height()));
        let resp =
            ui.interact(cell, Id::new(("modo", i)), if locked { Sense::hover() } else { Sense::click() });
        let selected = app.settings.capture == *cap;
        let col = if selected { GOLD } else { Color32::from_gray(if locked { 100 } else { 200 }) };
        ui.painter().text(
            cell.center(),
            Align2::CENTER_CENTER,
            *label,
            FontId::proportional(if selected { 16.0 } else { 15.0 }),
            col,
        );
        if selected {
            ui.painter().circle_filled(cell.center() + vec2(0.0, 14.0), 2.5, GOLD);
        }
        if resp.clicked() {
            app.actions.push(Action::SetCapture(*cap));
        }
    }
}

fn bottom_controls(app: &mut App, ui: &mut Ui, video: bool, recording: bool) {
    let c = app.layout.shutter;
    // Obturador
    let rect = Rect::from_center_size(c, Vec2::splat(84.0));
    let resp = ui.interact(rect, Id::new("obturador"), Sense::click());
    let pressed = resp.is_pointer_button_down_on();
    let p = ui.painter();
    p.circle_stroke(c, 37.0, Stroke::new(4.0_f32, Color32::WHITE));
    match (video, recording) {
        (true, true) => {
            let s = if pressed { 26.0 } else { 30.0 };
            p.rect_filled(Rect::from_center_size(c, Vec2::splat(s)), 6.0, REC);
        }
        (true, false) => {
            p.circle_filled(c, if pressed { 26.0 } else { 30.0 }, REC);
        }
        _ => {
            let busy = app.busy_capturing();
            let fill = if busy { GOLD } else { Color32::WHITE };
            p.circle_filled(c, if pressed { 27.0 } else { 31.0 }, fill);
            if app.settings.scene.uses_stacking() {
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    app.settings.scene.icon(),
                    FontId::proportional(22.0),
                    Color32::from_gray(60),
                );
            }
            if let Shot::Capturing { remaining, .. } = app.shot
                && remaining > 1
            {
                p.text(
                    c,
                    Align2::CENTER_CENTER,
                    remaining.to_string(),
                    FontId::proportional(22.0),
                    Color32::BLACK,
                );
            }
        }
    }
    if resp.clicked() {
        app.actions.push(Action::Shutter);
    }

    // Izquierda: galería o pausa
    let left = c - vec2(118.0, 0.0);
    if recording {
        let paused = app.rec.as_ref().map(|r| r.is_paused()).unwrap_or(false);
        if round_button(ui, "pausa", left, 26.0, if paused { "▶" } else { "⏸" }, paused, !app.rec_finishing)
        {
            app.actions.push(Action::TogglePause);
        }
    } else {
        let r = Rect::from_center_size(left, Vec2::splat(54.0));
        let resp = ui.interact(r, Id::new("galeria"), Sense::click());
        let p = ui.painter();
        if let Some(t) = &app.thumb {
            let size = t.size_vec2();
            let side = size.x.min(size.y);
            let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(side / size.x, side / size.y));
            p.image(t.id(), r, uv, Color32::WHITE);
            p.rect_stroke(r, 12.0, Stroke::new(2.0_f32, Color32::WHITE), StrokeKind::Inside);
        } else {
            p.rect_filled(r, 12.0, Color32::from_black_alpha(120));
            p.text(left, Align2::CENTER_CENTER, "🖼", FontId::proportional(22.0), Color32::WHITE);
        }
        if resp.clicked() {
            app.actions.push(Action::OpenGallery);
        }
    }

    // Derecha: cambiar cámara
    let right = c + vec2(118.0, 0.0);
    let can_switch = !recording
        && !app.busy_capturing()
        && app
            .cam
            .as_ref()
            .map(|c| c.cams.iter().any(|i| i.is_front()) && c.cams.iter().any(|i| !i.is_front()))
            .unwrap_or(false);
    if round_button(ui, "girar", right, 26.0, "🔄", false, can_switch) {
        app.actions.push(Action::SwitchCamera);
    }
}

fn pro_panel(app: &mut App, ui: &mut Ui, info: &camera::CamInfo, pr: Rect) {
    let bottom = app.layout.overlay_bottom - 50.0;
    let rect = Rect::from_min_max(pos2(pr.min.x + 8.0, bottom - 98.0), pos2(pr.max.x - 8.0, bottom));
    ui.painter().rect_filled(rect, 14.0, Color32::from_black_alpha(160));
    let live = app.live();
    let manual_ok = info.manual_sensor();
    ui.scope_builder(UiBuilder::new().max_rect(rect.shrink(8.0)), |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.horizontal(|ui| {
            let tabs = [
                (ProParam::Iso, "ISO"),
                (ProParam::Shutter, "Vel."),
                (ProParam::Focus, "Enfoque"),
                (ProParam::Awb, "Balance"),
                (ProParam::Ev, "EV"),
            ];
            for (p, label) in tabs {
                let enabled = match p {
                    ProParam::Iso | ProParam::Shutter => manual_ok,
                    ProParam::Focus => info.can_manual_focus(),
                    ProParam::Ev => app.pro.manual.is_none(),
                    ProParam::Awb => true,
                };
                let sel = app.pro.param == p;
                let r = ui.add_enabled(
                    enabled,
                    egui::Button::new(egui::RichText::new(label).size(14.0).color(if sel {
                        GOLD
                    } else {
                        Color32::WHITE
                    }))
                    .min_size(vec2(10.0, 30.0)),
                );
                if r.clicked() {
                    app.actions.push(Action::ProParam(p));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().slider_width = (rect.width() - 110.0).max(120.0);
            match app.pro.param {
                ProParam::Iso if manual_ok => {
                    let (t, iso) = app
                        .pro
                        .manual
                        .unwrap_or((live.exposure_ns.max(info.exposure.0), live.iso.max(info.iso.0)));
                    let mut v = iso as f64;
                    let r = ui.add(
                        egui::Slider::new(&mut v, info.iso.0 as f64..=info.iso.1 as f64)
                            .logarithmic(true)
                            .show_value(false),
                    );
                    if r.changed() {
                        app.actions.push(Action::ProManual(Some((t, v.round() as i32))));
                    }
                    ui.label(egui::RichText::new(format!("{}", v.round() as i32)).color(GOLD));
                    if ui.button("A").clicked() {
                        app.actions.push(Action::ProManual(None));
                    }
                }
                ProParam::Shutter if manual_ok => {
                    let (t, iso) = app
                        .pro
                        .manual
                        .unwrap_or((live.exposure_ns.max(info.exposure.0), live.iso.max(info.iso.0)));
                    let max_t = info.exposure.1.min(1_000_000_000);
                    let mut v = t as f64;
                    let r = ui.add(
                        egui::Slider::new(&mut v, info.exposure.0 as f64..=max_t as f64)
                            .logarithmic(true)
                            .show_value(false),
                    );
                    if r.changed() {
                        app.actions.push(Action::ProManual(Some((v as i64, iso))));
                    }
                    ui.label(egui::RichText::new(fmt_exposure(v as i64)).color(GOLD));
                    if ui.button("A").clicked() {
                        app.actions.push(Action::ProManual(None));
                    }
                }
                ProParam::Focus if info.can_manual_focus() => {
                    let mut d = app.pro.focus.unwrap_or(live.focus_dist.clamp(0.0, info.min_focus));
                    let r = ui.add(egui::Slider::new(&mut d, 0.0..=info.min_focus).show_value(false));
                    if r.changed() {
                        app.actions.push(Action::ProFocus(Some(d)));
                    }
                    ui.label(egui::RichText::new(fmt_focus(d)).color(GOLD));
                    if ui.button("A").clicked() {
                        app.actions.push(Action::ProFocus(None));
                    }
                }
                ProParam::Awb => {
                    let opts = [
                        (val::AWB_MODE_AUTO, "Auto"),
                        (val::AWB_MODE_DAYLIGHT, "☀"),
                        (val::AWB_MODE_CLOUDY_DAYLIGHT, "☁"),
                        (val::AWB_MODE_SHADE, "Sombra"),
                        (val::AWB_MODE_INCANDESCENT, "Foco"),
                        (val::AWB_MODE_FLUORESCENT, "Lámpara"),
                    ];
                    for (m, label) in opts {
                        if m != val::AWB_MODE_AUTO && !info.awb_modes.contains(&m) {
                            continue;
                        }
                        if ui.selectable_label(app.pro.awb == m, label).clicked() {
                            app.actions.push(Action::ProAwb(m));
                        }
                    }
                }
                _ => {
                    let (lo, hi) = info.ae_comp;
                    if hi > lo && app.pro.manual.is_none() {
                        let mut e = app.ev;
                        let r = ui.add(egui::Slider::new(&mut e, lo..=hi).show_value(false));
                        if r.changed() {
                            app.actions.push(Action::SetEv(e));
                        }
                        ui.label(egui::RichText::new(fmt_ev(app.ev, info.ae_step)).color(GOLD));
                    } else {
                        ui.label("Con ISO o velocidad manual, la exposición ya es manual.");
                    }
                }
            }
        });
        if !manual_ok {
            ui.label(
                egui::RichText::new("Esta cámara no permite ISO ni velocidad manual.")
                    .size(12.0)
                    .color(Color32::from_gray(180)),
            );
        }
    });
}

fn status_overlay(app: &mut App, ui: &mut Ui) {
    let pr = app.layout.preview;
    let msg: Option<(String, Option<(&str, Action)>)> = match app.perm {
        Perm::Granted => app.cam_status.clone().map(|m| (m, None)),
        Perm::Unknown => None,
        Perm::Asking => Some((
            "Lente necesita permiso para usar la cámara.".into(),
            Some(("Dar permiso", Action::RequestPermission)),
        )),
        Perm::Denied { permanent } => Some((
            if permanent {
                "Negaste el permiso de cámara. Actívalo en Ajustes ▸ Permisos ▸ Cámara.".into()
            } else {
                "Sin permiso de cámara no se puede tomar fotos.".into()
            },
            Some((if permanent { "Abrir ajustes" } else { "Dar permiso" }, Action::RequestPermission)),
        )),
    };
    if let Some((text, button)) = msg {
        let r = Rect::from_center_size(pr.center(), vec2(pr.width() - 48.0, 170.0));
        ui.painter().rect_filled(r, 18.0, Color32::from_rgba_premultiplied(24, 18, 18, 235));
        ui.scope_builder(UiBuilder::new().max_rect(r.shrink(18.0)), |ui| {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("📷").size(30.0));
                ui.label(egui::RichText::new(text).size(16.0));
                if let Some((label, action)) = button
                    && ui.button(egui::RichText::new(label).color(GOLD)).clicked()
                {
                    app.actions.push(action);
                }
            });
        });
    } else if app.preview_missing() {
        ui.painter().text(
            pr.center(),
            Align2::CENTER_CENTER,
            "Abriendo cámara…",
            FontId::proportional(15.0),
            Color32::from_gray(170),
        );
    }
}

// ====================================================================== Ajustes

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(14.0);
    ui.label(egui::RichText::new(title).size(14.0).strong().color(GOLD));
    ui.separator();
}

fn settings_screen(app: &mut App, ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        let safe = app.layout.safe;
        ui.add_space((safe.min.y - ui.min_rect().min.y).max(0.0) + 6.0);
        ui.horizontal(|ui| {
            if ui.button("← Volver").clicked() {
                app.actions.push(Action::CloseSettings);
            }
            ui.heading("Ajustes");
        });
        let before: Settings = app.settings.clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(safe.width() - 24.0);
            updates_section(app, ui);

            section(ui, "FOTO");
            let s = &mut app.settings;
            ui.checkbox(&mut s.volume_shutter, "Botones de volumen para tomar foto o grabar");
            ui.checkbox(&mut s.shutter_sound, "Sonido al disparar");
            ui.checkbox(&mut s.haptics, "Vibrar al disparar");
            ui.horizontal(|ui| {
                ui.label("Calidad JPEG");
                ui.add(egui::Slider::new(&mut s.jpeg_quality, 70..=100));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Resolución");
                ui.selectable_value(&mut s.photo_res, PhotoRes::Standard, "Normal (≈12 MP)");
                ui.selectable_value(&mut s.photo_res, PhotoRes::Max, "Máxima");
            });
            ui.horizontal(|ui| {
                ui.label("Fotos por ráfaga (Insectos)");
                ui.add(egui::Slider::new(&mut s.burst_count, 1..=20));
            });

            section(ui, "VIDEO");
            let info = app.cam.as_ref().and_then(|c| c.info()).cloned();
            let s = &mut app.settings;
            ui.horizontal_wrapped(|ui| {
                ui.label("Resolución");
                for r in [VideoRes::Hd720, VideoRes::Fhd1080, VideoRes::Uhd2160] {
                    let ok = info
                        .as_ref()
                        .map(|i| i.sizes(camera::FMT_PRIVATE).contains(&r.size()))
                        .unwrap_or(true);
                    ui.add_enabled_ui(ok || r == VideoRes::Fhd1080, |ui| {
                        ui.selectable_value(&mut s.video_res, r, r.label());
                    });
                }
            });
            ui.horizontal(|ui| {
                ui.label("Cuadros por segundo");
                ui.selectable_value(&mut s.video_fps, 30, "30");
                let can60 = info
                    .as_ref()
                    .map(|i| {
                        let (w, h) = s.video_res.size();
                        i.supports_fps(w, h, 60)
                    })
                    .unwrap_or(false);
                ui.add_enabled_ui(can60, |ui| {
                    ui.selectable_value(&mut s.video_fps, 60, "60");
                });
            });
            ui.checkbox(&mut s.hevc, "HEVC (H.265): videos más ligeros");
            ui.checkbox(&mut s.stabilization, "Estabilización de video");
            ui.checkbox(&mut s.audio, "Grabar sonido");
            ui.horizontal_wrapped(|ui| {
                ui.label("Timelapse");
                for f in Settings::TIMELAPSE_FACTORS {
                    ui.selectable_value(&mut s.timelapse_factor, f, format!("×{f}"));
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Tipo de video");
                ui.selectable_value(&mut s.video_kind, VideoKind::Normal, "Normal");
                ui.selectable_value(&mut s.video_kind, VideoKind::Timelapse, "Timelapse");
                ui.selectable_value(&mut s.video_kind, VideoKind::SlowMo, "Cámara lenta");
            });

            section(ui, "AYUDAS EN PANTALLA");
            let s = &mut app.settings;
            ui.checkbox(&mut s.grid, "Cuadrícula (regla de tercios)");
            ui.checkbox(&mut s.level, "Nivel del horizonte");
            ui.checkbox(&mut s.histogram, "Histograma");
            ui.checkbox(&mut s.zebra, "Cebra en zonas quemadas");
            ui.checkbox(&mut s.peaking, "Contorno de enfoque siempre (en Insectos ya va activado)");
            ui.checkbox(&mut s.suggestions, "Sugerir escena (luna, atardecer, noche, insectos)");

            section(ui, "ACERCA DE");
            ui.label(format!(
                "Lente {} · Rust nativo (Camera2 NDK, OpenGL ES, MediaCodec, AAudio)",
                version::CURRENT
            ));
            ui.label("Fotos y videos en: DCIM/Lente");
            if let Some(i) = &info {
                let nivel = match i.hw_level {
                    0 => "Limitado",
                    1 => "Completo",
                    2 => "Básico",
                    3 => "Nivel 3",
                    _ => "Externo",
                };
                ui.label(format!(
                    "Cámara {:?}: soporte {nivel} · manual {} · zoom {:.1}–{:.1}× · ISO {}–{}",
                    i.id,
                    if i.manual_sensor() { "sí" } else { "no" },
                    i.zoom.0,
                    i.zoom.1,
                    i.iso.0,
                    i.iso.1
                ));
            }
            if let Some(c) = &app.cam {
                ui.label(format!("Cámaras disponibles para apps: {}", c.cams.len()));
            }
            ui.add_space(40.0);
        });
        if before.video_res != app.settings.video_res || before.video_fps != app.settings.video_fps {
            // 60 cps puede no existir en la nueva resolución.
            if let Some(i) = app.cam.as_ref().and_then(|c| c.info()) {
                let (w, h) = app.settings.video_res.size();
                if app.settings.video_fps == 60 && !i.supports_fps(w, h, 60) {
                    app.settings.video_fps = 30;
                }
            }
        }
        if !settings_eq(&before, &app.settings) {
            app.actions.push(Action::SettingsChanged);
        }
    });
}

fn settings_eq(a: &Settings, b: &Settings) -> bool {
    serde_json::to_string(a).ok() == serde_json::to_string(b).ok()
}

fn updates_section(app: &mut App, ui: &mut Ui) {
    section(ui, "ACTUALIZACIONES");
    ui.label(format!("Versión instalada: {}", version::CURRENT));
    let mut auto = app.settings.auto_update;
    if ui.checkbox(&mut auto, "Buscar actualizaciones automáticamente").changed() {
        app.settings.auto_update = auto;
    }
    let state = app.updater.get();
    match &state {
        UpdState::Idle => {
            ui.label("Toca \"Buscar ahora\" para revisar si hay una versión nueva.");
        }
        UpdState::Checking => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Buscando…");
            });
        }
        UpdState::UpToDate => {
            ui.label(
                egui::RichText::new("✔ Tienes la versión más reciente.")
                    .color(Color32::from_rgb(140, 200, 120)),
            );
        }
        UpdState::Available(r) => {
            ui.label(
                egui::RichText::new(format!("★ Nueva versión {} ({})", r.version, r.published))
                    .color(GOLD)
                    .strong(),
            );
            if r.apk_size > 0 {
                ui.label(format!("Tamaño: {:.1} MB", r.apk_size as f64 / 1_048_576.0));
            }
            if ui
                .button(egui::RichText::new(format!("📥 Descargar e instalar {}", r.version)).color(GOLD))
                .clicked()
            {
                app.actions.push(Action::DownloadUpdate);
            }
            notes(ui, &r.notes);
        }
        UpdState::Downloading { release, progress } => {
            ui.label(format!("Descargando {}…", release.version));
            ui.add(egui::ProgressBar::new(*progress).show_percentage().animate(true));
        }
        UpdState::Ready { release, .. } => {
            ui.label(format!("Listo para instalar {}.", release.version));
            if ui.button(egui::RichText::new("Instalar").color(GOLD)).clicked() {
                app.actions.push(Action::DownloadUpdate);
            }
            notes(ui, &release.notes);
        }
        UpdState::Error(e) => {
            ui.label(egui::RichText::new(format!("⚠ {e}")).color(Color32::from_rgb(240, 150, 120)));
        }
    }
    ui.horizontal_wrapped(|ui| {
        let busy = matches!(state, UpdState::Checking | UpdState::Downloading { .. });
        if ui.add_enabled(!busy, egui::Button::new("🔃 Buscar ahora")).clicked() {
            app.actions.push(Action::CheckUpdate);
        }
        if ui.button("Ver todas las versiones").clicked() {
            app.actions.push(Action::OpenUrl(format!("https://github.com/{}/releases", version::REPO)));
        }
    });
}

fn notes(ui: &mut Ui, text: &str) {
    if text.is_empty() {
        return;
    }
    egui::Frame::new().fill(Color32::from_rgb(30, 25, 25)).corner_radius(10.0).inner_margin(10.0).show(
        ui,
        |ui| {
            ui.label(egui::RichText::new("Novedades").strong());
            for line in text.lines().take(30) {
                ui.label(line.trim_start_matches(['#', ' ']));
            }
        },
    );
}
