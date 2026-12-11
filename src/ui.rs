//! Interfaz (egui): pantalla de cámara y ajustes. Solo dibuja y junta acciones; la lógica vive
//! en `app.rs`.

use crate::app::{Action, App, Perm, ProParam, Screen, Shot, TestState, Wb};
use crate::camera::{self, val};
use crate::color::Profile;
use crate::settings::{Aspect, Capture, Flash, PhotoRes, Scene, Settings, StabMode, VideoKind, VideoRes};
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
    // Las flechas (← → ▸) solo vienen en la letra Hack: se agrega como respaldo del texto normal
    // (si no, salen como cuadritos).
    let mut fonts = egui::FontDefinitions::default();
    if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        fam.push("Hack".to_owned());
    }
    ctx.set_fonts(fonts);
    ctx.options_mut(|o| {
        o.max_passes = std::num::NonZeroUsize::new(1).expect("1");
        // Con el dedo es fácil moverse un poco al tocar: más tolerancia para que el toque cuente.
        o.input_options.max_click_dist = 14.0;
    });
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
    // Siempre sensible al toque: así, dejando el dedo encima, se abre la ayuda aunque esté apagado.
    let resp = ui.interact(rect, Id::new(id), Sense::click());
    ask_help(ui, &resp, id);
    let p = ui.painter();
    let mut bg = if active { GOLD } else { Color32::from_black_alpha(115) };
    if enabled && resp.is_pointer_button_down_on() {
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
        Screen::Diagnostics => diagnostics_screen(app, ctx),
        Screen::Tutorial => tutorial_screen(app, ctx),
    }
}

fn af_state_name(s: u8) -> &'static str {
    match s {
        val::AF_STATE_INACTIVE => "quieto",
        val::AF_STATE_PASSIVE_SCAN => "buscando (continuo)",
        val::AF_STATE_PASSIVE_FOCUSED => "enfocado (continuo)",
        val::AF_STATE_ACTIVE_SCAN => "buscando",
        val::AF_STATE_FOCUSED_LOCKED => "enfocado",
        val::AF_STATE_NOT_FOCUSED_LOCKED => "sin enfoque",
        _ => "sin enfoque (continuo)",
    }
}

const FOCUS_OK: Color32 = Color32::from_rgb(120, 220, 120);
const FOCUS_BAD: Color32 = Color32::from_rgb(255, 120, 90);

// ====================================================================== Cámara

fn camera_screen(app: &mut App, ctx: &egui::Context) {
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        let lay = app.layout;
        let pr = lay.preview;
        let video = app.settings.capture == Capture::Video;
        let recording = app.is_recording();
        let busy = app.busy_capturing();
        let info = app.info().cloned();
        let testing = app.selftest.is_some();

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
            draw_grid(&painter, pr, app.settings.grid_style);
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

        // --- Lupa del enfoque manual (la imagen la dibuja la GPU; aquí solo el marco)
        if let Some((_, dst)) = app.loupe() {
            painter.rect_stroke(dst, 4.0, Stroke::new(2.0_f32, GOLD), StrokeKind::Outside);
            text_shadow(&painter, dst.left_bottom() + vec2(6.0, -6.0), Align2::LEFT_BOTTOM, "×3", 13.0, GOLD);
            ctx.request_repaint();
        }

        // --- Enfoque por toque + exposición
        if let (Some(f), Some(info)) = (app.focus, info.as_ref()) {
            focus_marker(app, ui, &painter, info, f, pr);
        } else if matches!(app.shot, Shot::Prepare { af: true, .. }) {
            // Enfocando antes de disparar (sin punto tocado): marca al centro.
            let live = app.live();
            let col = focus_color(live.af_state);
            painter.rect_stroke(
                Rect::from_center_size(pr.center(), Vec2::splat(64.0)),
                4.0,
                Stroke::new(2.0_f32, col),
                StrokeKind::Middle,
            );
            ctx.request_repaint();
        }

        // --- Datos de exposición
        let pro_rect = (app.settings.scene == Scene::Pro).then(|| pro_panel_rect(app, pr));
        if let Some(info) = info.as_ref() {
            let live = app.live();
            if live.iso > 0 {
                let mut s = format!(
                    "ISO {}   {}   f/{:.2}",
                    live.iso,
                    fmt_exposure(live.exposure_ns),
                    if live.aperture > 0.0 { live.aperture } else { info.aperture }
                );
                let show_focus =
                    app.settings.scene.close_up() || app.settings.scene == Scene::Pro || app.mf.is_some();
                if show_focus && info.min_focus > 0.0 {
                    s.push_str(&format!("   ⌖ {}", fmt_focus(live.focus_dist)));
                }
                if let Wb::Kelvin(k) = app.pro.wb
                    && app.settings.scene == Scene::Pro
                {
                    s.push_str(&format!("   {k} K"));
                }
                let y = match pro_rect {
                    Some(r) => r.min.y - 6.0,
                    None if app.mf_panel => lay.overlay_bottom - 104.0,
                    None => lay.overlay_bottom - 56.0,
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

        // --- Lente de enfoque fijo (la macro de 2 MP): explicar cómo se usa
        let fixed_lens = info
            .as_ref()
            .map(|i| i.min_focus == 0.0 && !i.is_front() && app.selected_cam.is_some())
            .unwrap_or(false);
        if fixed_lens {
            let text = "🔬 Lente macro: enfoque fijo a unos 4 cm. Acerca o aleja el celular hasta que se vea nítido. Para más detalle usa 2×.";
            let galley = painter.layout(text.to_string(), FontId::proportional(13.0), Color32::WHITE, pr.width() - 90.0);
            let y = lay.overlay_bottom - 82.0;
            let bg = Rect::from_min_size(
                pos2(pr.min.x + 10.0, y - galley.size().y - 12.0),
                galley.size() + vec2(20.0, 12.0),
            );
            painter.rect_filled(bg, 10.0, Color32::from_black_alpha(160));
            painter.galley(bg.min + vec2(10.0, 6.0), galley, Color32::WHITE);
        }

        // --- Zoom y lentes
        if let Some(info) = info.as_ref() {
            zoom_chips(app, ui, info, pr);
        }

        // --- Herramientas de la escena (columna derecha) y barra de enfoque manual
        if !testing && let Some(info) = info.as_ref() {
            {
                scene_tools(app, ui, info, pr, recording || busy);
                if app.mf_panel && app.settings.scene != Scene::Pro && info.can_manual_focus() {
                    focus_bar(app, ui, info, pr);
                }
            }
        }

        // --- Explicación del contorno de enfoque
        if app.peaking_on()
            && let Some(t) = app.legend_at
            && t.elapsed() < Duration::from_secs(6)
        {
            let color = peaking_color_name(app.settings.peaking_color);
            let text = format!("◎ Contorno de enfoque: lo nítido se marca en {color}. Tócalo para apagarlo.");
            let galley = painter.layout(text, FontId::proportional(13.0), Color32::WHITE, pr.width() - 90.0);
            let y = lay.overlay_bottom
                - 112.0
                - if app.mf_panel { 50.0 } else { 0.0 }
                - if fixed_lens { 60.0 } else { 0.0 };
            let bg = Rect::from_min_size(
                pos2(pr.min.x + 10.0, y - galley.size().y - 12.0),
                galley.size() + vec2(20.0, 12.0),
            );
            painter.rect_filled(bg, 10.0, Color32::from_black_alpha(150));
            painter.galley(bg.min + vec2(10.0, 6.0), galley, Color32::WHITE);
            ctx.request_repaint_after(Duration::from_millis(500));
        }

        // --- Demasiado cerca para enfocar
        if let Some(msg) = app.too_close_msg() {
            let galley = painter.layout(msg, FontId::proportional(15.0), Color32::WHITE, pr.width() - 60.0);
            let c = pos2(pr.center().x, pr.center().y + 70.0);
            let bg = Rect::from_center_size(c, galley.size() + vec2(24.0, 16.0));
            painter.rect_filled(bg, 12.0, Color32::from_rgba_premultiplied(120, 40, 20, 220));
            painter.galley(bg.min + vec2(12.0, 8.0), galley, Color32::WHITE);
            ctx.request_repaint_after(Duration::from_millis(300));
        }

        // --- Pista de escena / sugerencia
        let hint = app.settings.scene.hint(app.settings.capture);
        if let Some(t) = app.hint_at
            && t.elapsed() < Duration::from_secs(5)
            && !hint.is_empty()
            && app.loupe().is_none()
        {
            let r = Rect::from_min_size(pr.min + vec2(12.0, 64.0), vec2(pr.width() - 80.0, 10.0));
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
            && !testing
            && app.interval.is_none()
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

        // --- Intervalómetro en marcha
        if let Some((next, done)) = app.interval {
            let left = next.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u32;
            let label = format!("⏳ {}/{} · próxima en {} s", done, app.settings.interval_count, left);
            let c = pos2(pr.center().x - 20.0, pr.min.y + 30.0);
            let r = Rect::from_center_size(c, vec2(230.0, 36.0));
            painter.rect_filled(r, 18.0, Color32::from_black_alpha(170));
            painter.text(c - vec2(12.0, 0.0), Align2::CENTER_CENTER, label, FontId::proportional(14.0), GOLD);
            let xr = Rect::from_center_size(pos2(r.max.x - 20.0, c.y), Vec2::splat(34.0));
            painter.text(xr.center(), Align2::CENTER_CENTER, "■", FontId::proportional(15.0), Color32::WHITE);
            if ui.interact(xr, Id::new("intervalo_x"), Sense::click()).clicked() {
                app.actions.push(Action::StopInterval);
            }
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        // --- Autoprueba en marcha
        if let Some(t) = app.selftest.as_ref() {
            let n = t.cases.len();
            let label = t.cases.get(t.idx).map(|c| c.label.clone()).unwrap_or_default();
            let r =
                Rect::from_center_size(pos2(pr.center().x, pr.min.y + 44.0), vec2(pr.width() - 40.0, 64.0));
            painter.rect_filled(r, 14.0, Color32::from_rgba_premultiplied(24, 18, 18, 230));
            painter.text(
                r.min + vec2(14.0, 18.0),
                Align2::LEFT_CENTER,
                format!("Autoprueba {}/{}  ·  {}", (t.idx + 1).min(n), n, label),
                FontId::proportional(14.0),
                Color32::WHITE,
            );
            let bar = Rect::from_min_size(r.min + vec2(14.0, 38.0), vec2(r.width() - 110.0, 8.0));
            painter.rect_filled(bar, 4.0, Color32::from_white_alpha(40));
            let k = t.idx as f32 / n.max(1) as f32;
            painter.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * k, 8.0)), 4.0, GOLD);
            let sr = Rect::from_center_size(pos2(r.max.x - 46.0, r.center().y + 8.0), vec2(80.0, 30.0));
            painter.rect_filled(sr, 15.0, WINE);
            painter.text(
                sr.center(),
                Align2::CENTER_CENTER,
                "Detener",
                FontId::proportional(13.0),
                Color32::WHITE,
            );
            if ui.interact(sr, Id::new("autoprueba_x"), Sense::click()).clicked() {
                app.actions.push(Action::StopSelfTest);
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        }

        // --- Estabilizador activo (video)
        if video && let Some(i) = info.as_ref() {
            let label = match app.settings.stab {
                StabMode::Off => None,
                StabMode::Standard => None,
                m if app.eis_active(i) => Some(format!("✋ {}", m.label())),
                m => Some(format!("✋ {} → estándar", m.label())),
            };
            if let Some(text) = label {
                let top = pr.min.y + if app.settings.histogram { 66.0 } else { 12.0 };
                let galley = painter.layout_no_wrap(text, FontId::proportional(13.0), GOLD);
                let bg = Rect::from_min_size(pos2(pr.min.x + 10.0, top), galley.size() + vec2(16.0, 8.0));
                painter.rect_filled(bg, 10.0, Color32::from_black_alpha(150));
                painter.galley(bg.min + vec2(8.0, 4.0), galley, GOLD);
            }
        }

        // --- Estados de disparo
        match app.shot {
            Shot::Steady { since } => {
                let a = (since.elapsed().as_secs_f32() * 6.0).sin() * 0.5 + 0.5;
                let c = pos2(pr.center().x, lay.overlay_bottom - 110.0);
                let r = Rect::from_center_size(c, vec2(190.0, 40.0));
                painter.rect_filled(r, 20.0, Color32::from_black_alpha(170));
                painter.text(
                    c,
                    Align2::CENTER_CENTER,
                    "✋ Quieto un instante…",
                    FontId::proportional(15.0),
                    GOLD.gamma_multiply(0.6 + 0.4 * a),
                );
                ctx.request_repaint();
            }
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
            Shot::Capturing { .. } if app.hold.is_some() => {
                let n = app.hold.map(|h| h.taken).unwrap_or(0);
                text_shadow(&painter, pr.center(), Align2::CENTER_CENTER, &n.to_string(), 64.0, GOLD);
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
            // Nivel del micrófono.
            if r.cfg.audio && r.cfg.kind == VideoKind::Normal && !app.rec_finishing {
                let lvl = r.ctl.level.load(std::sync::atomic::Ordering::Relaxed) as f32 / 1000.0;
                let bar = Rect::from_min_size(
                    pos2(rect.min.x + 30.0, rect.max.y + 4.0),
                    vec2(rect.width() - 60.0, 4.0),
                );
                painter.rect_filled(bar, 2.0, Color32::from_white_alpha(40));
                let col = if lvl > 0.95 {
                    REC
                } else if lvl > 0.7 {
                    GOLD
                } else {
                    FOCUS_OK
                };
                painter.rect_filled(
                    Rect::from_min_size(bar.min, vec2(bar.width() * lvl.sqrt(), 4.0)),
                    2.0,
                    col,
                );
            }
        }

        // --- Barra superior
        if !recording {
            top_bar(app, ui, video);
        }

        // --- Panel Pro
        if let (Some(info), Some(r)) = (info.as_ref(), pro_rect)
            && !testing
        {
            pro_panel(app, ui, info, r);
        }

        // --- Escenas y modo
        scene_row(app, ui, recording || busy || testing);
        mode_row(app, ui, recording || busy || testing);

        // --- Botones de abajo
        bottom_controls(app, ui, video, recording);

        // --- Mensajes de estado (permiso / cámara)
        status_overlay(app, ui);

        // --- Bienvenida (solo la primera vez): invitar al tutorial.
        if !app.settings.seen_welcome && app.perm == Perm::Granted && !testing {
            welcome_card(app, ui, pr);
        }

        // --- Ayuda pedida dejando el dedo sobre un botón.
        if let Some(topic) = take_help_request(ctx) {
            app.actions.push(Action::Help(topic));
        }

        // --- Avisos cortos
        if let Some((msg, t)) = app.toasts.last()
            && t.elapsed() < Duration::from_millis(2800)
        {
            let y = lay.overlay_bottom - 84.0 - if app.mf_panel { 50.0 } else { 0.0 };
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

fn welcome_card(app: &mut App, ui: &mut Ui, pr: Rect) {
    let r = Rect::from_center_size(pr.center(), vec2(pr.width() - 36.0, 270.0));
    ui.painter().rect_filled(r, 20.0, Color32::from_rgba_premultiplied(24, 18, 18, 240));
    ui.painter().rect_stroke(r, 20.0, Stroke::new(1.5_f32, GOLD), StrokeKind::Inside);
    ui.scope_builder(UiBuilder::new().max_rect(r.shrink(18.0)), |ui| {
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new("👋 ¡Hola!").size(26.0).strong());
            ui.label(
                egui::RichText::new("¿Quieres aprender a usar la cámara? Va despacio y paso a paso.")
                    .size(18.0),
            );
            ui.add_space(6.0);
            if big_button(ui, "▶ Sí, enséñame", true, r.width() - 60.0) {
                app.actions.push(Action::WelcomeDone);
                app.actions.push(Action::OpenTutorial);
            }
            if ui
                .add(
                    egui::Button::new(egui::RichText::new("Ahora no").size(17.0)).min_size(vec2(160.0, 44.0)),
                )
                .clicked()
            {
                app.actions.push(Action::WelcomeDone);
            }
            ui.label(
                egui::RichText::new(
                    "Después: toca ❓ abajo, o deja el dedo sobre cualquier botón para saber qué hace.",
                )
                .size(14.0)
                .color(Color32::from_gray(190)),
            );
        });
    });
}

fn draw_grid(painter: &egui::Painter, pr: Rect, style: u8) {
    let s = Stroke::new(1.0_f32, Color32::from_white_alpha(90));
    let fracs: &[f32] = match style {
        2 => &[0.25, 0.5, 0.75],
        3 => &[0.382, 0.618],
        _ => &[1.0 / 3.0, 2.0 / 3.0],
    };
    for k in fracs {
        let x = pr.min.x + pr.width() * k;
        let y = pr.min.y + pr.height() * k;
        painter.line_segment([pos2(x, pr.min.y), pos2(x, pr.max.y)], s);
        painter.line_segment([pos2(pr.min.x, y), pos2(pr.max.x, y)], s);
    }
}

fn focus_color(af_state: u8) -> Color32 {
    match af_state {
        val::AF_STATE_FOCUSED_LOCKED | val::AF_STATE_PASSIVE_FOCUSED => FOCUS_OK,
        val::AF_STATE_NOT_FOCUSED_LOCKED => FOCUS_BAD,
        _ => Color32::WHITE,
    }
}

fn peaking_color_name(c: u8) -> &'static str {
    match c {
        1 => "amarillo",
        2 => "verde",
        3 => "azul",
        4 => "blanco",
        _ => "rojo",
    }
}

/// Cuadro de enfoque con el estado real del enfoque (buscando, enfocado, sin enfoque) y la barra
/// de exposición.
fn focus_marker(
    app: &mut App,
    ui: &mut Ui,
    painter: &egui::Painter,
    info: &camera::CamInfo,
    f: crate::app::Focus,
    pr: Rect,
) {
    let lay = app.layout;
    let c = pos2(pr.min.x + f.uv.0 * pr.width(), pr.min.y + f.uv.1 * pr.height());
    let live = app.live();
    let t = f.at.elapsed().as_secs_f32();
    // Hasta que la cámara confirme el toque, el estado que reporta es el anterior.
    let confirmed = live.af_triggers != f.trig0 || t > 0.8;
    let scanning =
        !confirmed || matches!(live.af_state, val::AF_STATE_ACTIVE_SCAN | val::AF_STATE_PASSIVE_SCAN);
    let manual = app.mf.is_some() || !info.has_autofocus();
    let col = if manual {
        Color32::WHITE
    } else if f.locked && !scanning {
        GOLD
    } else {
        focus_color(live.af_state)
    };
    let pulse = if scanning && !manual { 4.0 * (t * 12.0).sin() } else { 0.0 };
    let size = 74.0 - 12.0 * (t * 6.0).min(1.0) + pulse;
    painter.rect_stroke(
        Rect::from_center_size(c, Vec2::splat(size)),
        4.0,
        Stroke::new(2.0_f32, col),
        StrokeKind::Middle,
    );
    if scanning {
        ui.ctx().request_repaint();
    }
    let label = if f.locked {
        Some(("🔒 AE/AF".to_string(), GOLD))
    } else if manual || !confirmed || t > 4.0 {
        None
    } else if live.af_state == val::AF_STATE_FOCUSED_LOCKED {
        Some((format!("✔ {}", fmt_focus(live.focus_dist)), FOCUS_OK))
    } else if live.af_state == val::AF_STATE_NOT_FOCUSED_LOCKED {
        let msg = if app.settings.scene.close_up() {
            "Muy cerca: aléjate un poco"
        } else {
            "No enfocó: toca otra vez"
        };
        Some((msg.to_string(), FOCUS_BAD))
    } else {
        None
    };
    if let Some((text, color)) = label {
        text_shadow(painter, c + vec2(0.0, -size / 2.0 - 12.0), Align2::CENTER_CENTER, &text, 13.0, color);
    }
    // Barra de exposición bajo el cuadro (si la exposición es automática).
    let auto_exposure = app.settings.scene != Scene::Moon
        && !(app.settings.scene == Scene::Pro && app.pro.iso.is_some() && app.pro.shutter.is_some());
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
            painter,
            knob + vec2(0.0, 20.0),
            Align2::CENTER_CENTER,
            &format!("☀ {}", fmt_ev(app.ev, info.ae_step)),
            13.0,
            Color32::WHITE,
        );
    }
}

/// Botoncito con texto para la columna de herramientas.
fn tool_button(ui: &mut Ui, id: &str, center: Pos2, label: &str, active: bool, enabled: bool) -> bool {
    let r = 18.0;
    let rect = Rect::from_center_size(center, Vec2::splat(r * 2.0 + 6.0));
    let resp = ui.interact(rect, Id::new(id), Sense::click());
    ask_help(ui, &resp, id);
    let p = ui.painter();
    let bg = if active { GOLD } else { Color32::from_black_alpha(125) };
    p.circle_filled(
        center,
        r,
        if enabled && resp.is_pointer_button_down_on() { bg.gamma_multiply(0.7) } else { bg },
    );
    let fg = if !enabled {
        Color32::from_gray(110)
    } else if active {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    let size = if label.chars().count() > 2 { 11.0 } else { 17.0 };
    p.text(center, Align2::CENTER_CENTER, label, FontId::proportional(size), fg);
    enabled && resp.clicked()
}

/// Herramientas de cada escena en una columna a la derecha de la vista previa.
fn scene_tools(app: &mut App, ui: &mut Ui, info: &camera::CamInfo, pr: Rect, locked: bool) {
    let x = pr.max.x - 28.0;
    let mut y = pr.min.y + 72.0;
    let step = 46.0;
    let photo = app.settings.capture == Capture::Photo;
    let scene = app.settings.scene;
    let mut changed = false;

    // Contorno de enfoque (no se quita: se puede apagar y volver a prender).
    let closeup = scene.close_up();
    let on =
        if closeup { app.settings.peaking_closeup || app.settings.peaking } else { app.settings.peaking };
    if tool_button(ui, "t_contorno", pos2(x, y), "◎", on, true) {
        if closeup {
            app.settings.peaking_closeup = !on;
            if on {
                app.settings.peaking = false;
            }
        } else {
            app.settings.peaking = !on;
        }
        app.legend_at = Some(Instant::now());
        app.toast(if on { "Contorno de enfoque apagado" } else { "Contorno de enfoque encendido" });
        changed = true;
    }
    y += step;

    // Enfoque manual (en Pro está en su panel).
    if info.can_manual_focus() && scene != Scene::Pro {
        if tool_button(ui, "t_enfoque", pos2(x, y), "⌖", app.mf_panel || app.mf.is_some(), true) {
            app.mf_panel = !app.mf_panel;
            if !app.mf_panel && app.mf.is_some() {
                app.actions.push(Action::ManualFocus(None));
            }
        }
        y += step;
    }

    if photo {
        match scene {
            Scene::Auto => {
                if tool_button(ui, "t_hdr", pos2(x, y), "HDR", app.settings.hdr_auto, !locked) {
                    app.settings.hdr_auto = !app.settings.hdr_auto;
                    let on = app.settings.hdr_auto;
                    app.toast(if on {
                        "HDR: junta 5 tomas para proteger el cielo y aclarar sombras"
                    } else {
                        "HDR apagado"
                    });
                    changed = true;
                }
                y += step;
            }
            Scene::Insects => {
                let n = app.settings.burst_count;
                if tool_button(ui, "t_rafaga", pos2(x, y), &format!("×{n}"), n > 1, !locked) {
                    app.settings.burst_count = match n {
                        0..=1 => 3,
                        2..=3 => 5,
                        4..=5 => 10,
                        _ => 1,
                    };
                    let n = app.settings.burst_count;
                    app.toast(if n == 1 {
                        "Una foto por toque".to_string()
                    } else {
                        format!("Ráfaga de {n} fotos por toque")
                    });
                    changed = true;
                }
                y += step;
            }
            Scene::Macro | Scene::Plants if info.can_manual_focus() => {
                if tool_button(ui, "t_apilar", pos2(x, y), "📚", app.settings.focus_stack, !locked) {
                    app.settings.focus_stack = !app.settings.focus_stack;
                    let on = app.settings.focus_stack;
                    app.toast(if on {
                        "Apilar enfoque: 8 tomas de cerca a lejos, todo nítido (no muevas el celular)"
                    } else {
                        "Apilar enfoque apagado"
                    });
                    changed = true;
                }
                y += step;
            }
            Scene::Pro => {
                if info.raw_size().is_some() {
                    if tool_button(ui, "t_raw", pos2(x, y), "RAW", app.settings.raw, !locked) {
                        app.settings.raw = !app.settings.raw;
                        let on = app.settings.raw;
                        app.toast(if on { "RAW: también se guarda un DNG" } else { "RAW apagado" });
                        changed = true;
                    }
                    y += step;
                }
                let b = app.settings.bracket;
                let label = if b == 0 { "AEB".to_string() } else { format!("±{b}") };
                if tool_button(ui, "t_aeb", pos2(x, y), &label, b > 0, !locked) {
                    app.settings.bracket = match b {
                        0 => 3,
                        3 => 5,
                        _ => 0,
                    };
                    let b = app.settings.bracket;
                    app.toast(if b == 0 {
                        "Horquillado apagado".to_string()
                    } else {
                        format!("Horquillado: {b} fotos con distinta exposición")
                    });
                    changed = true;
                }
                y += step;
            }
            _ => {}
        }
        // Intervalómetro (todas las escenas de foto).
        let running = app.interval.is_some();
        if tool_button(ui, "t_intervalo", pos2(x, y), "⏳", running, !locked || running) {
            app.actions.push(if running { Action::StopInterval } else { Action::StartInterval });
        }
    }
    if changed {
        app.actions.push(Action::SettingsChanged);
    }
}

/// Barra de enfoque manual (cualquier escena): ∞ a la izquierda, lo más cerca a la derecha.
fn focus_bar(app: &mut App, ui: &mut Ui, info: &camera::CamInfo, pr: Rect) {
    let y = app.layout.overlay_bottom - 74.0;
    let r = Rect::from_min_max(pos2(pr.min.x + 10.0, y - 22.0), pos2(pr.max.x - 10.0, y + 22.0));
    ui.painter().rect_filled(r, 16.0, Color32::from_black_alpha(150));
    let live = app.live();
    let max = info.min_focus;
    let d = app.mf.unwrap_or(live.focus_dist.clamp(0.0, max));
    let track = Rect::from_min_max(pos2(r.min.x + 34.0, y - 18.0), pos2(r.max.x - 110.0, y + 18.0));
    let resp = ui.interact(track, Id::new("barra_enfoque"), Sense::click_and_drag());
    ask_help(ui, &resp, "barra_enfoque");
    if (resp.dragged() || resp.clicked())
        && let Some(p) = resp.interact_pointer_pos()
    {
        let k = ((p.x - track.min.x) / track.width()).clamp(0.0, 1.0);
        app.actions.push(Action::ManualFocus(Some(k * max)));
    }
    let p = ui.painter();
    p.text(pos2(r.min.x + 18.0, y), Align2::CENTER_CENTER, "∞", FontId::proportional(16.0), Color32::WHITE);
    p.line_segment(
        [pos2(track.min.x, y), pos2(track.max.x, y)],
        Stroke::new(2.0_f32, Color32::from_white_alpha(150)),
    );
    let k = if max > 0.0 { d / max } else { 0.0 };
    let knob = pos2(track.min.x + k * track.width(), y);
    p.circle_filled(knob, 10.0, if app.mf.is_some() { GOLD } else { Color32::from_gray(200) });
    p.text(
        pos2(track.max.x + 34.0, y),
        Align2::CENTER_CENTER,
        fmt_focus(d),
        FontId::proportional(13.0),
        if app.mf.is_some() { GOLD } else { Color32::WHITE },
    );
    let af = Rect::from_center_size(pos2(r.max.x - 28.0, y), vec2(44.0, 30.0));
    let auto = app.mf.is_none();
    p.rect_filled(af, 15.0, if auto { GOLD } else { Color32::from_white_alpha(40) });
    p.text(
        af.center(),
        Align2::CENTER_CENTER,
        "AF",
        FontId::proportional(14.0),
        if auto { Color32::BLACK } else { Color32::WHITE },
    );
    if ui.interact(af, Id::new("barra_enfoque_af"), Sense::click()).clicked() {
        app.actions.push(Action::ManualFocus(None));
    }
}

fn top_bar(app: &mut App, ui: &mut Ui, video: bool) {
    let r = app.layout.top_bar;
    let y = r.center().y;
    let n = if video { 6.0 } else { 5.0 };
    let step = r.width() / n;
    let x = |i: f32| r.min.x + step * (i + 0.5);
    let rad = 19.0;
    let testing = app.selftest.is_some();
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
            !testing,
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
        if resp.clicked() && !testing {
            app.actions.push(Action::CycleVideoRes);
        }
        // Estabilizador: apagado → estándar → súper estable → fijo.
        let stab = app.settings.stab;
        if round_button(ui, "estabilizador", pos2(x(3.0), y), rad, "✋", stab != StabMode::Off, !testing) {
            app.actions.push(Action::CycleStab);
        }
        small_badge(ui, pos2(x(3.0), y), stab.short());
        let audio_ok = app.settings.video_kind == VideoKind::Normal;
        let mic = if app.settings.audio && audio_ok { "🎤" } else { "🔇" };
        if round_button(ui, "audio", pos2(x(4.0), y), rad, mic, false, audio_ok) {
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
        if round_button(ui, "timer", pos2(x(1.0), y), rad, "⏱", app.settings.timer_s > 0, !testing) {
            app.actions.push(Action::CycleTimer);
        }
        if app.settings.timer_s > 0 {
            small_badge(ui, pos2(x(1.0), y), &format!("{}s", app.settings.timer_s));
        }
        if round_button(ui, "grid", pos2(x(2.0), y), rad, "⊞", app.settings.grid, true) {
            app.actions.push(Action::ToggleGrid);
        }
        // Proporción de la foto.
        let label = app.settings.photo_aspect.label();
        let rr = Rect::from_center_size(pos2(x(3.0), y), vec2(step - 14.0, 32.0));
        let locked = app.busy_capturing() || testing;
        let resp =
            ui.interact(rr, Id::new("proporcion"), if locked { Sense::hover() } else { Sense::click() });
        ask_help(ui, &resp, "proporcion");
        ui.painter().rect_filled(rr, 16.0, Color32::from_black_alpha(115));
        ui.painter().text(
            rr.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.0),
            Color32::WHITE,
        );
        if resp.clicked() {
            app.settings.photo_aspect = match app.settings.photo_aspect {
                Aspect::R4x3 => Aspect::R16x9,
                Aspect::R16x9 => Aspect::R4x3,
            };
            app.actions.push(Action::SettingsChanged);
        }
    }
    let update_ready = matches!(app.updater.get(), UpdState::Available(_) | UpdState::Ready { .. });
    let last = n - 1.0;
    if round_button(ui, "ajustes", pos2(x(last), y), rad, "⚙", false, !testing) {
        app.actions.push(Action::OpenSettings);
    }
    if update_ready {
        ui.painter().circle_filled(pos2(x(last) + 14.0, y - 14.0), 5.0, GOLD);
    }
}

fn zoom_chips(app: &mut App, ui: &mut Ui, info: &camera::CamInfo, pr: Rect) {
    let Some(main) = app.main_index() else { return };
    let current = app.cam.as_ref().and_then(|c| c.current()).unwrap_or(main);
    let lenses = if app.is_recording() || app.selftest.is_some() {
        Vec::new()
    } else {
        app.cam.as_ref().map(|c| c.lens_options(main)).unwrap_or_default()
    };
    // (etiqueta, cámara, zoom dentro de esa cámara, factor equivalente)
    let mut chips: Vec<(String, Option<usize>, f32, f32)> = Vec::new();
    let cur_factor = lenses.iter().find(|l| l.0 == current).map(|l| l.1).unwrap_or(1.0);
    // La lente macro va aparte (su factor no es de zoom).
    for (idx, f, kind) in &lenses {
        if *kind == "Macro" {
            chips.push(("🔬".into(), Some(*idx), 1.0, *f + 1000.0));
        }
    }
    for (idx, f, kind) in &lenses {
        if *f < 1.0 && *kind != "Macro" {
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
    for (idx, f, kind) in &lenses {
        if *f > 1.0 && *kind != "Macro" {
            chips.push((format!("{:.0}", f), Some(*idx), 1.0, *f));
        }
    }
    if chips.len() < 2 {
        return;
    }
    let on_macro = lenses.iter().any(|l| l.0 == current && l.2 == "Macro");
    let eff = cur_factor * app.zoom;
    let best = if on_macro {
        chips.iter().position(|c| c.3 >= 1000.0).unwrap_or(0)
    } else {
        chips
            .iter()
            .enumerate()
            .filter(|(_, c)| c.3 < 1000.0)
            .min_by(|a, b| (a.1.3 - eff).abs().total_cmp(&(b.1.3 - eff).abs()))
            .map(|(i, _)| i)
            .unwrap_or(0)
    };
    let n = chips.len() as f32;
    let w = 44.0;
    let total = n * w + (n - 1.0) * 6.0;
    let y = app.layout.overlay_bottom - 26.0;
    let mut x = pr.center().x - total / 2.0 + w / 2.0;
    let _ = info;
    for (i, (label, idx, z, f)) in chips.iter().enumerate() {
        let c = pos2(x, y);
        let active = i == best;
        let r = Rect::from_center_size(c, vec2(w, 34.0));
        let resp = ui.interact(r, Id::new(("zoom", i)), Sense::click());
        ask_help(ui, &resp, if *f >= 1000.0 { "zoom_macro" } else { "zoom" });
        let p = ui.painter();
        p.circle_filled(
            c,
            if active { 19.0 } else { 16.0 },
            Color32::from_black_alpha(if active { 170 } else { 120 }),
        );
        let text = if *f >= 1000.0 {
            label.clone()
        } else if active && (eff - f).abs() > 0.05 {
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

/// Escenas en una fila que se desliza con el dedo (son 9 y no caben todas).
fn scene_row(app: &mut App, ui: &mut Ui, locked: bool) {
    let r = app.layout.scenes;
    let cw = 70.0f32.max(r.width() / Scene::ALL.len() as f32);
    let current = app.settings.scene;
    let mut picked = None;
    ui.scope_builder(UiBuilder::new().max_rect(r), |ui| {
        egui::ScrollArea::horizontal()
            .id_salt("escenas")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                ui.horizontal(|ui| {
                    for (i, s) in Scene::ALL.iter().enumerate() {
                        let (cell, resp) = ui.allocate_exact_size(
                            vec2(cw, r.height()),
                            if locked { Sense::hover() } else { Sense::click() },
                        );
                        if resp.long_touched() {
                            ask_help_topic(ui, crate::tutorial::topic_for_scene(*s));
                        }
                        let selected = current == *s;
                        if selected && app.scene_scrolled != Some(current) {
                            ui.scroll_to_rect(cell, Some(egui::Align::Center));
                        }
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
                        let _ = i;
                        if resp.clicked() && !selected {
                            picked = Some(*s);
                        }
                    }
                });
            });
    });
    app.scene_scrolled = Some(current);
    if let Some(s) = picked {
        app.actions.push(Action::SetScene(s));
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
        ask_help(ui, &resp, if *cap == Capture::Photo { "foto" } else { "video" });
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
    // ❓ Tutorial (siempre a la mano).
    if round_button(ui, "ayuda", pos2(r.max.x - 30.0, c.y), 17.0, "❓", false, app.selftest.is_none()) {
        app.actions.push(Action::OpenTutorial);
    }
}

fn bottom_controls(app: &mut App, ui: &mut Ui, video: bool, recording: bool) {
    let c = app.layout.shutter;
    // Obturador
    let rect = Rect::from_center_size(c, Vec2::splat(84.0));
    let resp = ui.interact(rect, Id::new("obturador"), Sense::click());
    let pressed = resp.is_pointer_button_down_on();
    // Mantener presionado (fotos): ráfaga hasta soltar.
    let mut suppress_click = false;
    let hold_ok = !video && app.settings.hold_burst && !app.stack_photo() && app.selftest.is_none();
    if pressed {
        let since = *app.shutter_down.get_or_insert_with(Instant::now);
        if hold_ok && !app.hold_requested && since.elapsed() > Duration::from_millis(450) {
            app.hold_requested = true;
            app.actions.push(Action::HoldBurst(true));
        }
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    } else if let Some(since) = app.shutter_down.take() {
        if app.hold_requested {
            app.hold_requested = false;
            suppress_click = true;
            app.actions.push(Action::HoldBurst(false));
        } else if since.elapsed() > Duration::from_millis(750) && app.selftest.is_none() {
            // Toque largo sin ráfaga (video o ráfaga apagada): egui ya no lo cuenta como toque,
            // pero sí es un disparo si el dedo se soltó sobre el botón.
            let over = ui.input(|i| i.pointer.latest_pos()).map(|p| rect.contains(p)).unwrap_or(false);
            if over && !resp.clicked() {
                app.actions.push(Action::Shutter);
            }
        }
    }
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
            if app.stack_photo() || (app.settings.scene.can_focus_stack() && app.settings.focus_stack) {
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
                && app.hold.is_none()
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
    let recent_hold = app.hold_ended.map(|t| t.elapsed() < Duration::from_millis(400)).unwrap_or(false);
    if resp.clicked() && !suppress_click && !recent_hold && app.selftest.is_none() {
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
        ask_help(ui, &resp, "galeria");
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
        if resp.clicked() && app.selftest.is_none() {
            app.actions.push(Action::OpenGallery);
        }
    }

    // Derecha: cambiar cámara
    let right = c + vec2(118.0, 0.0);
    let can_switch = !recording
        && !app.busy_capturing()
        && app.selftest.is_none()
        && app
            .cam
            .as_ref()
            .map(|c| c.cams.iter().any(|i| i.is_front()) && c.cams.iter().any(|i| !i.is_front()))
            .unwrap_or(false);
    if round_button(ui, "girar", right, 26.0, "🔄", false, can_switch) {
        app.actions.push(Action::SwitchCamera);
    }
}

/// Rectángulo del panel Pro (más alto en la pestaña "Más").
fn pro_panel_rect(app: &App, pr: Rect) -> Rect {
    let bottom = app.layout.overlay_bottom - 50.0;
    let h = match app.pro.param {
        ProParam::More => 196.0,
        ProParam::Awb => 140.0,
        _ => 104.0,
    };
    Rect::from_min_max(pos2(pr.min.x + 8.0, bottom - h), pos2(pr.max.x - 8.0, bottom))
}

fn auto_button(ui: &mut Ui, label: &str, active: bool) -> bool {
    let text =
        egui::RichText::new(label).size(14.0).color(if active { Color32::BLACK } else { Color32::WHITE });
    let b = egui::Button::new(text)
        .fill(if active { GOLD } else { Color32::from_white_alpha(30) })
        .min_size(vec2(40.0, 30.0));
    ui.add(b).clicked()
}

fn pro_panel(app: &mut App, ui: &mut Ui, info: &camera::CamInfo, rect: Rect) {
    ui.painter().rect_filled(rect, 14.0, Color32::from_black_alpha(165));
    let live = app.live();
    let manual_ok = info.manual_sensor();
    let video = app.settings.capture == Capture::Video;
    ui.scope_builder(UiBuilder::new().max_rect(rect.shrink(8.0)), |ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 6.0);
        ui.spacing_mut().button_padding = vec2(7.0, 5.0);
        egui::ScrollArea::horizontal().id_salt("pro_pestanas").show(ui, |ui| {
            ui.horizontal(|ui| {
                let tabs = [
                    (ProParam::Iso, "ISO"),
                    (ProParam::Shutter, "Vel."),
                    (ProParam::Focus, "Enfoque"),
                    (ProParam::Awb, "Balance"),
                    (ProParam::Ev, "EV"),
                    (ProParam::Profile, "Perfil"),
                    (ProParam::More, "Más"),
                ];
                for (p, label) in tabs {
                    let enabled = match p {
                        ProParam::Iso | ProParam::Shutter => manual_ok,
                        ProParam::Focus => info.can_manual_focus(),
                        _ => true,
                    };
                    let sel = app.pro.param == p;
                    let r = ui.add_enabled(
                        enabled,
                        egui::Button::new(egui::RichText::new(label).size(13.5).color(if sel {
                            GOLD
                        } else {
                            Color32::WHITE
                        }))
                        .min_size(vec2(10.0, 30.0)),
                    );
                    if r.clicked() {
                        app.actions.push(Action::ProParam(p));
                    }
                    if r.long_touched() {
                        ask_help_topic(
                            ui,
                            match p {
                                ProParam::Iso => "pro_iso",
                                ProParam::Shutter => "pro_velocidad",
                                ProParam::Focus => "pro_enfoque",
                                ProParam::Awb => "pro_balance",
                                ProParam::Ev => "pro_ev",
                                ProParam::Profile => "pro_perfil",
                                ProParam::More => "pro_mas",
                            },
                        );
                    }
                }
            });
        });
        ui.spacing_mut().slider_width = (rect.width() - 130.0).max(120.0);
        match app.pro.param {
            ProParam::Iso if manual_ok => {
                ui.horizontal(|ui| {
                    let mut v = app.pro.iso.unwrap_or(live.iso.max(info.iso.0)) as f64;
                    let r = ui.add(
                        egui::Slider::new(&mut v, info.iso.0 as f64..=info.iso.1 as f64)
                            .logarithmic(true)
                            .show_value(false),
                    );
                    if r.changed() {
                        app.actions.push(Action::ProIso(Some(v.round() as i32)));
                    }
                    ui.label(egui::RichText::new(format!("{}", v.round() as i32)).color(GOLD));
                    if auto_button(ui, "A", app.pro.iso.is_none()) {
                        app.actions.push(Action::ProIso(None));
                    }
                });
            }
            ProParam::Shutter if manual_ok => {
                ui.horizontal(|ui| {
                    let max_t = if video {
                        1_000_000_000 / app.record_fps(info).max(1) as i64
                    } else {
                        info.exposure.1.min(4_000_000_000)
                    };
                    let mut v =
                        app.pro.shutter.unwrap_or(live.exposure_ns.max(info.exposure.0)).min(max_t) as f64;
                    let r = ui.add(
                        egui::Slider::new(&mut v, info.exposure.0 as f64..=max_t as f64)
                            .logarithmic(true)
                            .show_value(false),
                    );
                    if r.changed() {
                        app.actions.push(Action::ProShutter(Some(v as i64)));
                    }
                    ui.label(egui::RichText::new(fmt_exposure(v as i64)).color(GOLD));
                    if auto_button(ui, "A", app.pro.shutter.is_none()) {
                        app.actions.push(Action::ProShutter(None));
                    }
                });
            }
            ProParam::Focus if info.can_manual_focus() => {
                ui.horizontal(|ui| {
                    let mut d = app.mf.unwrap_or(live.focus_dist.clamp(0.0, info.min_focus));
                    ui.label("∞");
                    let r = ui.add(egui::Slider::new(&mut d, 0.0..=info.min_focus).show_value(false));
                    if r.changed() {
                        app.actions.push(Action::ManualFocus(Some(d)));
                    }
                    ui.label(egui::RichText::new(fmt_focus(d)).color(GOLD));
                    if auto_button(ui, "AF", app.mf.is_none()) {
                        app.actions.push(Action::ManualFocus(None));
                    }
                });
            }
            ProParam::Awb => {
                ui.horizontal_wrapped(|ui| {
                    if ui.selectable_label(app.pro.wb == Wb::Auto, "Auto").clicked() {
                        app.actions.push(Action::ProWb(Wb::Auto));
                    }
                    let opts = [
                        (val::AWB_MODE_DAYLIGHT, "☀ Sol"),
                        (val::AWB_MODE_CLOUDY_DAYLIGHT, "☁ Nublado"),
                        (val::AWB_MODE_SHADE, "Sombra"),
                        (val::AWB_MODE_INCANDESCENT, "Foco"),
                        (val::AWB_MODE_FLUORESCENT, "Lámpara"),
                    ];
                    for (m, label) in opts {
                        if info.awb_modes.contains(&m)
                            && ui.selectable_label(app.pro.wb == Wb::Preset(m), label).clicked()
                        {
                            app.actions.push(Action::ProWb(Wb::Preset(m)));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let mut k = match app.pro.wb {
                        Wb::Kelvin(k) => k as f32,
                        _ => 5500.0,
                    };
                    ui.spacing_mut().slider_width = (rect.width() - 150.0).max(100.0);
                    let r =
                        ui.add(egui::Slider::new(&mut k, 2000.0..=10000.0).step_by(100.0).show_value(false));
                    if r.changed() {
                        app.actions.push(Action::ProWb(Wb::Kelvin(k as u32)));
                    }
                    let exact = info.manual_color();
                    ui.label(
                        egui::RichText::new(format!("{} K{}", k as u32, if exact { "" } else { " ≈" }))
                            .color(if matches!(app.pro.wb, Wb::Kelvin(_)) { GOLD } else { Color32::WHITE }),
                    );
                });
            }
            ProParam::Profile => {
                ui.horizontal(|ui| {
                    for p in [Profile::Normal, Profile::Vivid, Profile::Flat] {
                        if ui.selectable_label(app.settings.profile == p, p.label()).clicked() {
                            app.actions.push(Action::SetProfile(p));
                        }
                    }
                });
                let note = if info.tonemap_curve {
                    "Vivo: más contraste y color. Plano: para editar después."
                } else {
                    "Tu cámara no deja cambiar la curva: el perfil no tendrá efecto."
                };
                ui.label(egui::RichText::new(note).size(12.0).color(Color32::from_gray(190)));
            }
            ProParam::More => pro_more(app, ui, info),
            _ => {
                ui.horizontal(|ui| {
                    let (lo, hi) = info.ae_comp;
                    let both_fixed = app.pro.iso.is_some() && app.pro.shutter.is_some();
                    if hi > lo && !both_fixed {
                        let mut e = app.ev;
                        let r = ui.add(egui::Slider::new(&mut e, lo..=hi).show_value(false));
                        if r.changed() {
                            app.actions.push(Action::SetEv(e));
                        }
                        ui.label(egui::RichText::new(fmt_ev(app.ev, info.ae_step)).color(GOLD));
                    } else {
                        ui.label("Con ISO y velocidad fijos, la exposición ya es manual.");
                    }
                });
            }
        }
        if !manual_ok && matches!(app.pro.param, ProParam::Iso | ProParam::Shutter) {
            ui.label(
                egui::RichText::new("Esta cámara no permite ISO ni velocidad manual.")
                    .size(12.0)
                    .color(Color32::from_gray(180)),
            );
        } else if app.pro.iso.is_some() != app.pro.shutter.is_some()
            && matches!(app.pro.param, ProParam::Iso | ProParam::Shutter)
        {
            ui.label(
                egui::RichText::new(
                    "El otro valor se ajusta solo para que la foto no salga ni oscura ni quemada.",
                )
                .size(12.0)
                .color(Color32::from_gray(190)),
            );
        }
    });
}

/// Pestaña "Más" del modo Pro: RAW, horquillado, intervalómetro y ráfaga.
fn pro_more(app: &mut App, ui: &mut Ui, info: &camera::CamInfo) {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        let raw_ok = info.raw_size().is_some();
        ui.add_enabled_ui(raw_ok, |ui| {
            changed |= ui
                .checkbox(&mut app.settings.raw, if raw_ok { "RAW (DNG)" } else { "RAW (no disponible)" })
                .changed();
        });
        changed |= ui.checkbox(&mut app.settings.hold_burst, "Ráfaga al mantener").changed();
    });
    ui.horizontal(|ui| {
        ui.label("Horquillado");
        for (v, label) in [(0u8, "No"), (3, "3"), (5, "5")] {
            changed |= ui.selectable_value(&mut app.settings.bracket, v, label).changed();
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("⏳ Cada");
        for t in Settings::INTERVALS {
            let label = if t >= 60 { format!("{}m", t / 60) } else { format!("{t}s") };
            changed |= ui.selectable_value(&mut app.settings.interval_s, t, label).changed();
        }
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = 120.0;
        changed |=
            ui.add(egui::Slider::new(&mut app.settings.interval_count, 2..=500).text("fotos")).changed();
        let running = app.interval.is_some();
        if ui.button(egui::RichText::new(if running { "■ Parar" } else { "▶ Iniciar" }).color(GOLD)).clicked()
        {
            app.actions.push(if running { Action::StopInterval } else { Action::StartInterval });
        }
    });
    if changed {
        app.actions.push(Action::SettingsChanged);
    }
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

/// Título de sección con "❓ ¿Qué es?" que abre la explicación en el tutorial.
fn section_help(app: &mut App, ui: &mut Ui, title: &str, topic: &'static str) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(14.0).strong().color(GOLD));
        if ui.small_button("❓ ¿Qué es?").clicked() {
            app.actions.push(Action::Help(topic));
        }
    });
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
            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("❓ Tutorial: cómo se usa todo, paso a paso").size(17.0).color(GOLD),
                    )
                    .min_size(vec2(safe.width() - 24.0, 48.0)),
                )
                .clicked()
            {
                app.actions.push(Action::OpenTutorial);
            }
            updates_section(app, ui);

            section_help(app, ui, "FOTO", "ajustes_foto");
            let app_raw_ok = app.info().map(|i| i.raw_size().is_some()).unwrap_or(false);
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
            ui.horizontal_wrapped(|ui| {
                ui.label("Proporción");
                ui.selectable_value(&mut s.photo_aspect, Aspect::R4x3, "4:3");
                ui.selectable_value(&mut s.photo_aspect, Aspect::R16x9, "16:9");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Perfil de color");
                for p in [Profile::Normal, Profile::Vivid, Profile::Flat] {
                    ui.selectable_value(&mut s.profile, p, p.label());
                }
            });
            ui.checkbox(&mut s.hdr_auto, "HDR en Auto (junta 5 tomas: cielo sin quemar y sombras claras)");
            ui.checkbox(&mut s.focus_stack, "Apilar enfoque en Macro y Plantas (todo nítido de cerca)");
            ui.checkbox(&mut s.hold_burst, "Mantener el obturador = ráfaga hasta soltar");
            let raw_ok = app_raw_ok;
            ui.add_enabled_ui(raw_ok, |ui| {
                ui.checkbox(
                    &mut s.raw,
                    if raw_ok {
                        "Guardar también RAW (DNG) en Auto, Insectos y Pro"
                    } else {
                        "RAW (DNG): tu cámara no lo ofrece a otras apps"
                    },
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Horquillado en Pro");
                ui.selectable_value(&mut s.bracket, 0, "No");
                ui.selectable_value(&mut s.bracket, 3, "3 fotos");
                ui.selectable_value(&mut s.bracket, 5, "5 fotos");
            });
            ui.horizontal_wrapped(|ui| {
                ui.label("Intervalómetro: cada");
                for t in Settings::INTERVALS {
                    let label = if t >= 60 { format!("{} min", t / 60) } else { format!("{t} s") };
                    ui.selectable_value(&mut s.interval_s, t, label);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Fotos del intervalómetro");
                ui.add(egui::Slider::new(&mut s.interval_count, 2..=500));
            });

            section_help(app, ui, "VIDEO", "ajustes_video");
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
            ui.horizontal_wrapped(|ui| {
                ui.label("Calidad");
                ui.selectable_value(&mut s.video_quality, 0, "Normal");
                ui.selectable_value(&mut s.video_quality, 1, "Alta");
                ui.selectable_value(&mut s.video_quality, 2, "Máxima");
            });
            ui.checkbox(&mut s.hevc, "HEVC (H.265): videos más ligeros");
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

            section_help(app, ui, "ESTABILIZADOR", "estabilizador");
            let eis_ok = app.info().cloned().map(|i| app.eis_supported(&i)).unwrap_or(false);
            let s = &mut app.settings;
            ui.horizontal_wrapped(|ui| {
                ui.label("Video");
                for m in [StabMode::Off, StabMode::Standard, StabMode::Super, StabMode::Locked] {
                    ui.add_enabled_ui(!m.gyro() || eis_ok, |ui| {
                        ui.selectable_value(&mut s.stab, m, m.label());
                    });
                }
            });
            notes_small(
                ui,
                "Estándar: el de la cámara. Súper estable: mide cuánto se mueve la imagen en cada cuadro \
                 (de cerca, casi todo el temblor es mover el celular de lado) y el giro con el giroscopio, y \
                 corrige cada cuadro; graba en 4K por dentro para tener margen sin perder detalle. Fijo: como \
                 un trípode. Los dos últimos solo con la cámara trasera y no en cámara lenta.",
            );
            ui.checkbox(&mut s.steady_shot, "Fotos: disparo estable (espera a que el pulso se quede quieto)");
            ui.checkbox(&mut s.stab_photo_preview, "Fotos: vista previa estabilizada por la cámara");

            section_help(app, ui, "AYUDAS EN PANTALLA", "nivel");
            let s = &mut app.settings;
            ui.checkbox(&mut s.grid, "Cuadrícula");
            ui.horizontal_wrapped(|ui| {
                ui.label("Tipo");
                ui.selectable_value(&mut s.grid_style, 1, "Tercios");
                ui.selectable_value(&mut s.grid_style, 2, "4×4");
                ui.selectable_value(&mut s.grid_style, 3, "Áurea");
            });
            ui.checkbox(&mut s.level, "Nivel del horizonte");
            ui.checkbox(&mut s.histogram, "Histograma");
            ui.checkbox(&mut s.zebra, "Cebra en zonas quemadas");
            ui.checkbox(&mut s.peaking_closeup, "Contorno de enfoque en Insectos, Macro y Plantas");
            ui.checkbox(&mut s.peaking, "Contorno de enfoque en todas las escenas");
            ui.horizontal_wrapped(|ui| {
                ui.label("Color del contorno");
                for (i, name) in ["Rojo", "Amarillo", "Verde", "Azul", "Blanco"].iter().enumerate() {
                    ui.selectable_value(&mut s.peaking_color, i as u8, *name);
                }
            });
            notes_small(ui, "El contorno marca con color los bordes que están nítidos: sirve para saber qué quedó enfocado. No sale en la foto.");
            ui.checkbox(&mut s.suggestions, "Sugerir escena (luna, atardecer, noche, insectos)");

            section_help(app, ui, "DIAGNÓSTICO", "diagnostico");
            if ui.button(egui::RichText::new("🔧 Diagnóstico y autoprueba").color(GOLD)).clicked() {
                app.actions.push(Action::OpenDiagnostics);
            }
            notes_small(ui, "Prueba sola cada escena en foto y video, y muestra el registro de errores.");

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
                let hidden = c.cams.iter().filter(|i| i.hidden).count();
                ui.label(format!(
                    "Cámaras que se pueden usar: {}{}",
                    c.cams.len(),
                    if hidden > 0 { format!(" ({hidden} escondidas por el sistema, encontradas)") } else { String::new() }
                ));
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
    section_help(app, ui, "ACTUALIZACIONES", "actualizaciones");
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

fn notes_small(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(13.0).color(Color32::from_gray(170)));
}

// ====================================================================== Diagnóstico

fn diagnostics_screen(app: &mut App, ctx: &egui::Context) {
    egui::CentralPanel::default().show(ctx, |ui| {
        let safe = app.layout.safe;
        ui.add_space((safe.min.y - ui.min_rect().min.y).max(0.0) + 6.0);
        ui.horizontal(|ui| {
            if ui.button("← Volver").clicked() {
                app.actions.push(Action::CloseSettings);
            }
            ui.heading("Diagnóstico");
        });
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(safe.width() - 24.0);
            section(ui, "AUTOPRUEBA");
            notes_small(
                ui,
                "Toma una foto y graba un video corto con cada escena (unos 2 minutos). Deja el celular quieto apuntando a algo con luz.",
            );
            let mut cleanup = app.settings.test_cleanup;
            if ui.checkbox(&mut cleanup, "Borrar las fotos y videos de prueba al terminar").changed() {
                app.settings.test_cleanup = cleanup;
                app.actions.push(Action::SettingsChanged);
            }
            let can = app.selftest.is_none() && !app.is_recording() && !app.busy_capturing();
            if ui.add_enabled(can, egui::Button::new(egui::RichText::new("▶ Iniciar autoprueba").color(GOLD))).clicked() {
                app.actions.push(Action::StartSelfTest);
            }
            if !app.last_test.is_empty() {
                let ok = app.last_test.iter().filter(|c| matches!(c.state, TestState::Ok(_))).count();
                ui.label(egui::RichText::new(format!("Última prueba: {ok} de {} bien", app.last_test.len())).strong());
                for c in &app.last_test {
                    let (icon, color, detail) = match &c.state {
                        TestState::Ok(m) => ("✔", FOCUS_OK, m.as_str()),
                        TestState::Failed(m) => ("✖", FOCUS_BAD, m.as_str()),
                        TestState::Pending => ("·", Color32::from_gray(140), "no se probó"),
                        TestState::Running => ("…", Color32::from_gray(200), "interrumpida"),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(icon).color(color));
                        ui.label(&c.label);
                        ui.label(egui::RichText::new(detail).size(13.0).color(Color32::from_gray(170)));
                    });
                }
            }

            section(ui, "CÁMARA ACTUAL");
            if let Some(i) = app.info().cloned() {
                let live = app.live();
                ui.label(format!(
                    "Enfoque: {} · distancia {} · lente {}",
                    af_state_name(live.af_state),
                    fmt_focus(live.focus_dist),
                    if live.lens_moving { "moviéndose" } else { "quieta" }
                ));
                ui.label(format!(
                    "Exposición: ISO {} · {} · estado AE {}",
                    live.iso,
                    fmt_exposure(live.exposure_ns),
                    live.ae_state
                ));
                let peaking = if app.peaking_on() { "encendido" } else { "apagado" };
                ui.label(format!("Contorno de enfoque: {peaking}"));
                let gyro = app.sensors.motion.has_gyro.load(std::sync::atomic::Ordering::Relaxed);
                ui.label(format!(
                    "Estabilizador: {} · giroscopio {} ({:.3} rad/s) · propio {} · modos de la cámara {:?} · OIS {:?}",
                    app.settings.stab.label(),
                    if gyro { "sí" } else { "no" },
                    app.sensors.motion.turn_speed().min(99.0),
                    if app.eis_active(&i) { "activo" } else if app.eis_supported(&i) { "listo" } else { "no disponible" },
                    i.vstab_modes,
                    i.ois_modes
                ));
                cam_details(ui, &i);
            } else {
                ui.label("Sin cámara abierta.");
            }

            section(ui, "TODAS LAS CÁMARAS");
            if let Some(c) = app.cam.as_ref() {
                let main_fov = app.main_index().and_then(|m| c.cams.get(m)).map(|i| i.fov()).unwrap_or(1.0);
                for (n, i) in c.cams.iter().enumerate() {
                    ui.label(
                        egui::RichText::new(format!(
                            "#{n} · id {} · {}{}",
                            i.id.to_string_lossy(),
                            i.lens_kind(main_fov),
                            if i.hidden { " · escondida" } else { "" }
                        ))
                        .strong(),
                    );
                    cam_details(ui, i);
                }
                ui.label(format!("Lista del sistema: {}", c.listed.join(", ")));
                if !c.skipped.is_empty() {
                    ui.label(format!("Descartadas: {}", c.skipped.join(", ")));
                }
            }

            section(ui, "REGISTRO");
            ui.horizontal(|ui| {
                if ui.button("Borrar registro").clicked() {
                    app.actions.push(Action::ClearLog);
                }
                ui.label(format!("Lente {}", version::CURRENT));
            });
            let lines = crate::logbuf::lines();
            for l in lines.iter().rev().take(150) {
                let color = if l.contains(" ERROR ") {
                    FOCUS_BAD
                } else if l.contains(" AVISO ") {
                    GOLD
                } else {
                    Color32::from_gray(190)
                };
                ui.label(egui::RichText::new(l).monospace().size(11.0).color(color));
            }
            ui.add_space(40.0);
        });
    });
}

fn cam_details(ui: &mut Ui, i: &camera::CamInfo) {
    let nivel = match i.hw_level {
        0 => "limitado",
        1 => "completo",
        2 => "básico",
        3 => "nivel 3",
        _ => "externo",
    };
    let afm: Vec<String> = i.af_modes.iter().map(|m| m.to_string()).collect();
    if !i.physical_ids.is_empty() {
        ui.label(
            egui::RichText::new(format!("lentes físicas: {}", i.physical_ids.join(", ")))
                .size(12.5)
                .color(Color32::from_gray(185)),
        );
    }
    ui.label(
        egui::RichText::new(format!(
            "soporte {nivel} · manual {} · color manual {} · RAW {} · AF [{}] · enfoca a {} · zoom {:.1}–{:.1}× · ISO {}–{} · {}–{}",
            if i.manual_sensor() { "sí" } else { "no" },
            if i.manual_color() { "sí" } else { "no" },
            i.raw_size().map(|r| format!("{}×{}", r.0, r.1)).unwrap_or_else(|| "no".into()),
            afm.join(","),
            if i.min_focus > 0.0 { fmt_focus(i.min_focus) } else { "fijo".into() },
            i.zoom.0,
            i.zoom.1,
            i.iso.0,
            i.iso.1,
            fmt_exposure(i.exposure.0),
            fmt_exposure(i.exposure.1),
        ))
        .size(12.5)
        .color(Color32::from_gray(185)),
    );
}

// ====================================================================== Tutorial

/// Pide la ayuda de un botón si se dejó el dedo encima (se abre al terminar de dibujar).
fn ask_help(ui: &Ui, resp: &egui::Response, widget: &str) {
    if resp.long_touched()
        && let Some(topic) = crate::tutorial::topic_for_widget(widget)
    {
        ask_help_topic(ui, topic);
    }
}

fn ask_help_topic(ui: &Ui, topic: &'static str) {
    ui.ctx().data_mut(|d| d.insert_temp(Id::new("ayuda_pedida"), topic));
}

fn take_help_request(ctx: &egui::Context) -> Option<&'static str> {
    ctx.data_mut(|d| d.remove_temp::<&'static str>(Id::new("ayuda_pedida")))
}

/// Botón grande y fácil de tocar.
fn big_button(ui: &mut Ui, text: &str, gold: bool, width: f32) -> bool {
    let t = egui::RichText::new(text).size(20.0).color(if gold { Color32::BLACK } else { Color32::WHITE });
    let b = egui::Button::new(t)
        .fill(if gold { GOLD } else { Color32::from_rgb(48, 40, 40) })
        .corner_radius(14.0)
        .min_size(vec2(width, 54.0));
    ui.add(b).clicked()
}

fn tutorial_screen(app: &mut App, ctx: &egui::Context) {
    use crate::tutorial::{Group, TOPICS, Try};
    egui::CentralPanel::default().show(ctx, |ui| {
        let safe = app.layout.safe;
        let w = safe.width() - 28.0;
        ui.add_space((safe.min.y - ui.min_rect().min.y).max(0.0) + 6.0);
        ui.horizontal(|ui| {
            if ui.button(egui::RichText::new("← Volver").size(18.0)).clicked() {
                app.actions.push(Action::CloseTutorial);
            }
            ui.heading("❓ Tutorial");
            if !app.tut.index && ui.button(egui::RichText::new("☰ Temas").size(18.0)).clicked() {
                app.tut.index = true;
            }
        });
        ui.add_space(4.0);

        if app.tut.index {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(w);
                ui.label(
                    egui::RichText::new(
                        "Aquí aprendes a usar todo, despacio y paso a paso. Nada avanza solo: tú decides cuándo seguir.",
                    )
                    .size(18.0),
                );
                ui.label(
                    egui::RichText::new(
                        "Si algo no se entiende, toca «😕 No entendí» y te lo explico de otra forma, más fácil.",
                    )
                    .size(18.0)
                    .color(GOLD),
                );
                ui.add_space(6.0);
                if big_button(ui, "▶ Empezar desde el principio", true, w) {
                    go_topic(app, 0);
                }
                for g in Group::ALL {
                    ui.add_space(14.0);
                    ui.label(egui::RichText::new(g.title()).size(17.0).strong().color(GOLD));
                    for (i, t) in TOPICS.iter().enumerate().filter(|(_, t)| t.group == g) {
                        let b = egui::Button::new(egui::RichText::new(format!("{}   {}", t.icon, t.title)).size(18.0))
                            .min_size(vec2(w, 46.0));
                        if ui.add(b).clicked() {
                            go_topic(app, i);
                        }
                    }
                }
                ui.add_space(40.0);
            });
            return;
        }

        let n = TOPICS.len();
        let idx = app.tut.idx.min(n - 1);
        let t = &TOPICS[idx];
        ui.label(
            egui::RichText::new(format!("Tema {} de {}  ·  {}", idx + 1, n, t.group.title()))
                .size(14.0)
                .color(Color32::from_gray(180)),
        );
        ui.add(egui::ProgressBar::new((idx + 1) as f32 / n as f32).desired_height(6.0));
        // Contenido con desplazamiento; abajo quedan fijos los botones para cambiar de tema.
        let nav_h = 70.0;
        let avail = (ui.available_height() - nav_h).max(120.0);
        egui::ScrollArea::vertical().max_height(avail).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(w);
            ui.add_space(6.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(t.icon).size(52.0));
                ui.label(egui::RichText::new(t.title).size(26.0).strong());
            });
            ui.add_space(8.0);
            card(ui, w, Color32::from_rgb(30, 25, 25), |ui| {
                ui.label(egui::RichText::new("¿Qué es?").size(16.0).color(GOLD).strong());
                ui.label(egui::RichText::new(t.what).size(21.0));
            });
            ui.add_space(8.0);
            ui.label(egui::RichText::new("¿Cómo se usa?").size(16.0).color(GOLD).strong());
            let shown = app.tut.steps.clamp(1, t.steps.len());
            for (k, step) in t.steps.iter().take(shown).enumerate() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(format!(" {} ", k + 1)).size(20.0).strong().color(Color32::BLACK).background_color(GOLD));
                    ui.label(egui::RichText::new(*step).size(20.0));
                });
                ui.add_space(4.0);
            }
            if shown < t.steps.len() {
                if big_button(ui, &format!("👉 Siguiente paso ({} de {})", shown + 1, t.steps.len()), true, w) {
                    app.tut.steps = shown + 1;
                }
                if ui.link(egui::RichText::new("Ver todos los pasos de una vez").size(15.0)).clicked() {
                    app.tut.steps = t.steps.len();
                }
            } else {
                ui.label(egui::RichText::new("✔ ¡Esos son todos los pasos!").size(18.0).color(FOCUS_OK));
            }
            ui.add_space(10.0);
            if !app.tut.simple {
                if big_button(ui, "😕 No entendí", false, w) {
                    app.tut.simple = true;
                    app.tut.steps = t.steps.len();
                }
            } else {
                card(ui, w, WINE, |ui| {
                    ui.label(egui::RichText::new("Dicho más fácil:").size(16.0).color(GOLD).strong());
                    ui.label(egui::RichText::new(t.simple).size(22.0));
                });
                ui.label(
                    egui::RichText::new("¿Todavía no? Escúchalo con 🔊 o pruébalo con 📷: lo entiendes mejor haciéndolo.")
                        .size(15.0)
                        .color(Color32::from_gray(190)),
                );
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let speak = egui::RichText::new(if app.tut.simple { "🔊 Escuchar lo fácil" } else { "🔊 Escuchar" }).size(19.0);
                if ui.add(egui::Button::new(speak).min_size(vec2(150.0, 48.0))).clicked() {
                    app.actions.push(Action::TutSpeak(crate::tutorial::speech(t, app.tut.simple)));
                }
                if t.try_it != Try::None
                    && ui
                        .add(egui::Button::new(egui::RichText::new("📷 Probarlo ahora").size(19.0).color(GOLD)).min_size(vec2(150.0, 48.0)))
                        .clicked()
                {
                    app.actions.push(Action::TutTry(t.try_it));
                }
            });
            if let Some((m, at)) = &app.tut.voice_msg
                && at.elapsed() < Duration::from_secs(6)
            {
                ui.label(egui::RichText::new(m.as_str()).size(15.0).color(Color32::from_gray(200)));
                ctx.request_repaint_after(Duration::from_millis(500));
            }
            ui.add_space(20.0);
        });
        // Navegación entre temas.
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let bw = (w - 16.0) / 2.0;
            if idx > 0 {
                if big_button(ui, "← Anterior", false, bw) {
                    go_topic(app, idx - 1);
                }
            } else if big_button(ui, "☰ Temas", false, bw) {
                app.tut.index = true;
            }
            if idx + 1 < n {
                if big_button(ui, "Siguiente tema →", true, bw) {
                    go_topic(app, idx + 1);
                }
            } else if big_button(ui, "✔ Terminar", true, bw) {
                app.actions.push(Action::CloseTutorial);
            }
        });
    });
}

fn go_topic(app: &mut App, i: usize) {
    crate::android::tts_stop();
    app.tut.idx = i;
    app.tut.index = false;
    app.tut.steps = 1;
    app.tut.simple = false;
    app.tut.voice_msg = None;
}

fn card(ui: &mut Ui, w: f32, fill: Color32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(fill).corner_radius(14.0).inner_margin(14.0).show(ui, |ui| {
        ui.set_width(w - 28.0);
        add(ui);
    });
}
