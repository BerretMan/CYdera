//! Icônes dessinées au pinceau : la police de l'interface n'a pas les symboles (⟳ ▲ ◌ …).
use eframe::egui::{self, Color32, Pos2, Shape, Stroke};

/// Flèche circulaire « actualiser » : arc de ≈ 290° terminé par une pointe, centrée en `c`, de rayon `r`.
/// `angle` (radians) la fait tourner (pendant une synchro).
pub fn refresh(painter: &egui::Painter, c: Pos2, r: f32, color: Color32, angle: f32) {
    let stroke = Stroke::new((r * 0.24).max(1.6), color);
    let (start, sweep) = (angle - 1.3, 4.7_f32);
    let pt = |a: f32| Pos2::new(c.x + r * a.cos(), c.y + r * a.sin());
    let n = 28;
    let pts: Vec<Pos2> = (0..=n).map(|i| pt(start + sweep * i as f32 / n as f32)).collect();
    painter.add(Shape::line(pts, stroke));
    // pointe au bout de l'arc, tangente au cercle
    let end = start + sweep;
    let tip = pt(end);
    let tangent = egui::vec2(-end.sin(), end.cos());
    let normal = egui::vec2(end.cos(), end.sin());
    let h = r * 0.95;
    let a = tip + tangent * h * 0.85;
    let b = tip + normal * h * 0.6;
    let d = tip - normal * h * 0.6;
    painter.add(Shape::convex_polygon(vec![a, b, d], color, Stroke::NONE));
}

/// Sens d'un pictogramme fléché.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Play,
    Pause,
    Prev,
    Next,
}

/// Bouton à pictogramme dessiné (pas de dépendance aux polices d'emoji), avec libellé pour les
/// lecteurs d'écran, info-bulle et cible de `min` × hauteur de ligne au moins.
pub fn icon_button(ui: &mut egui::Ui, glyph: Glyph, color: Color32, label: &str, tip: &str) -> egui::Response {
    let h = ui.spacing().interact_size.y.max(28.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(h.max(34.0), h), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let v = ui.style().interact(&resp);
    ui.painter().rect(rect, egui::CornerRadius::same(3), v.weak_bg_fill, v.bg_stroke, egui::StrokeKind::Inside);
    let c = rect.center();
    let s = Stroke::new(2.0, color);
    let k = 5.0;
    match glyph {
        Glyph::Play => {
            ui.painter().add(Shape::convex_polygon(
                vec![Pos2::new(c.x - k * 0.7, c.y - k), Pos2::new(c.x + k * 1.0, c.y), Pos2::new(c.x - k * 0.7, c.y + k)],
                color,
                Stroke::NONE,
            ));
        }
        Glyph::Pause => {
            for dx in [-k * 0.55, k * 0.55] {
                ui.painter().line_segment([Pos2::new(c.x + dx, c.y - k), Pos2::new(c.x + dx, c.y + k)], Stroke::new(2.6, color));
            }
        }
        Glyph::Prev | Glyph::Next => {
            let d = if glyph == Glyph::Prev { -1.0 } else { 1.0 };
            let tip = Pos2::new(c.x + d * k * 0.6, c.y);
            ui.painter().add(Shape::line(vec![Pos2::new(c.x - d * k * 0.6, c.y - k), tip, Pos2::new(c.x - d * k * 0.6, c.y + k)], s));
        }
    }
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}
