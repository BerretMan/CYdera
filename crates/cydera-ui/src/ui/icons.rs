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
