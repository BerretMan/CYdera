//! Texte d'un PDF avec la position de chaque caractère, pour la recherche (Ctrl+F) de l'aperçu.
//!
//! `hayro` ne fournit pas d'extraction de texte : on interprète chaque page avec un `Device` qui reçoit les glyphes
//! posés (unicode + matrice) au lieu de les dessiner. La recherche ignore la casse, les accents, les ligatures et les
//! espaces (les PDF de LaTeX n'ont souvent pas de vrais espaces, seulement des écarts) : « design pattern » trouve
//! « Design Patterns » et « designpattern ». Un saut de ligne ou de colonne coupe le texte : une recherche ne le franchit pas.
use hayro::hayro_interpret::font::GlyphRun;
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::kurbo::{Affine, BezPath, Point, Rect};
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask,
    interpret_page,
};
use hayro::hayro_syntax::Pdf;
use std::sync::Arc;

/// Séparateur de lignes dans le texte normalisé : n'apparaît jamais dans une recherche.
const BARRIER: char = '\n';

/// Texte d'une page : boîte de chaque caractère brut (points PDF, origine en haut à gauche), et version normalisée.
#[derive(Default)]
pub struct PageText {
    /// `[x0, y0, x1, y1]` de chaque caractère brut (avant normalisation).
    rects: Vec<[f32; 4]>,
    norm: Vec<char>,
    /// Pour chaque caractère normalisé, son indice dans `chars`.
    map: Vec<u32>,
}

/// Un résultat : caractères bruts `start..=end` de la page `page`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub page: usize,
    start: usize,
    end: usize,
}

impl PageText {
    fn finish(chars: Vec<char>, rects: Vec<[f32; 4]>) -> Self {
        let (mut norm, mut map) = (Vec::with_capacity(chars.len()), Vec::with_capacity(chars.len()));
        for (i, c) in chars.iter().enumerate() {
            for n in normalize_char(*c) {
                norm.push(n);
                map.push(i as u32);
            }
        }
        Self { rects, norm, map }
    }

    pub fn is_empty(&self) -> bool {
        self.norm.iter().all(|c| *c == BARRIER)
    }
}

impl Hit {
    /// Boîte du résultat (points PDF, origine en haut à gauche).
    pub fn rect(&self, pages: &[PageText]) -> Option<[f32; 4]> {
        let p = pages.get(self.page)?;
        let r = p.rects.get(self.start..=self.end)?;
        let mut u = *r.first()?;
        for b in r {
            u = [u[0].min(b[0]), u[1].min(b[1]), u[2].max(b[2]), u[3].max(b[3])];
        }
        Some(u)
    }
}

/// Un caractère normalisé (0, 1 ou plusieurs) : minuscule, sans accent, ligatures dépliées, espaces supprimés.
fn normalize_char(c: char) -> Vec<char> {
    let c = match c {
        'à' | 'â' | 'ä' | 'á' | 'À' | 'Â' | 'Ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
        'î' | 'ï' | 'í' | 'Î' | 'Ï' => 'i',
        'ô' | 'ö' | 'ó' | 'Ô' | 'Ö' => 'o',
        'ù' | 'û' | 'ü' | 'ú' | 'Ù' | 'Û' | 'Ü' => 'u',
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        '\u{FB00}' => return vec!['f', 'f'],
        '\u{FB01}' => return vec!['f', 'i'],
        '\u{FB02}' => return vec!['f', 'l'],
        '\u{FB03}' => return vec!['f', 'f', 'i'],
        '\u{FB04}' => return vec!['f', 'f', 'l'],
        '\u{2019}' | '\u{2018}' => '\'',
        '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
        c => c,
    };
    if c == BARRIER {
        return vec![BARRIER];
    }
    if c.is_whitespace() || c.is_control() || matches!(c, '\u{00AD}' | '\u{200B}') {
        return Vec::new();
    }
    c.to_lowercase().collect()
}

/// Texte de la recherche normalisé (vide = rien à chercher).
pub fn normalize_query(q: &str) -> Vec<char> {
    q.chars().filter(|c| *c != BARRIER).flat_map(normalize_char).collect()
}

/// Tous les résultats, dans l'ordre du document.
pub fn search(pages: &[PageText], q: &[char]) -> Vec<Hit> {
    let mut hits = Vec::new();
    if q.is_empty() {
        return hits;
    }
    for (page, p) in pages.iter().enumerate() {
        if p.norm.len() < q.len() {
            continue;
        }
        let mut i = 0;
        while i + q.len() <= p.norm.len() {
            if p.norm[i..i + q.len()] == *q {
                hits.push(Hit { page, start: p.map[i] as usize, end: p.map[i + q.len() - 1] as usize });
                i += q.len();
            } else {
                i += 1;
            }
        }
    }
    hits
}

/// Reçoit les glyphes de la page (au lieu de les dessiner) et en fait une liste de caractères positionnés.
struct TextDevice {
    chars: Vec<char>,
    rects: Vec<[f32; 4]>,
    /// Origine et vecteurs « 1 em » (horizontal, vertical) du glyphe précédent, pour repérer les sauts de ligne.
    last: Option<(Point, hayro::hayro_interpret::kurbo::Vec2, hayro::hayro_interpret::kurbo::Vec2)>,
}

impl TextDevice {
    fn barrier(&mut self) {
        if self.chars.last().is_some_and(|c| *c != BARRIER) {
            self.chars.push(BARRIER);
            self.rects.push([0.0; 4]);
        }
    }
}

impl<'a> Device<'a> for TextDevice {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        let glyphs = run.glyphs();
        for (i, g) in glyphs.iter().enumerate() {
            // L'espace du glyphe est en millièmes d'em (UNITS_PER_EM = 1000).
            let t: Affine = props.transform * g.transform();
            let o = t * Point::ZERO;
            let ex = t * Point::new(1000.0, 0.0) - o;
            let ey = t * Point::new(0.0, 1000.0) - o;
            let (lx, ly) = (ex.hypot2(), ey.hypot2());
            if lx < 1e-9 || ly < 1e-9 {
                continue;
            }
            if let Some((po, pex, pey)) = self.last {
                let d = o - po;
                let perp = d.dot(pey) / pey.hypot2();
                let along = d.dot(pex) / pex.hypot2();
                if perp.abs() > 0.4 || !(-0.5..=4.0).contains(&along) {
                    self.barrier();
                }
            }
            self.last = Some((o, ex, ey));
            // Largeur : écart jusqu'au glyphe suivant du même passage, sinon une demi-em.
            let w = glyphs
                .get(i + 1)
                .map(|n| {
                    let no = (props.transform * n.transform()) * Point::ZERO;
                    ((no - o).dot(ex) / lx) as f32
                })
                .filter(|w| (0.05..=1.5).contains(w))
                .unwrap_or(0.5)
                * 1000.0;
            let Some(s) = g.as_unicode() else { continue };
            let corners = [(0.0, -200.0), (w as f64, -200.0), (w as f64, 800.0), (0.0, 800.0)].map(|(x, y)| t * Point::new(x, y));
            let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for c in corners {
                x0 = x0.min(c.x);
                y0 = y0.min(c.y);
                x1 = x1.max(c.x);
                y1 = y1.max(c.y);
            }
            let rect = [x0 as f32, y0 as f32, x1 as f32, y1 as f32];
            let mut push = |c: char| {
                self.chars.push(c);
                self.rects.push(rect);
            };
            match s {
                BfString::Char(c) => push(c),
                BfString::String(st) => st.chars().for_each(&mut push),
            }
        }
    }
}

/// Texte de toutes les pages (appelé hors du fil de l'interface).
pub fn extract(data: Arc<Vec<u8>>) -> Result<Vec<PageText>, String> {
    let pdf = Pdf::new(data).map_err(|e| format!("PDF illisible ({e:?})"))?;
    let cache = InterpreterCache::new();
    let mut out = Vec::new();
    for page in pdf.pages().iter() {
        let (w, h) = page.render_dimensions();
        let transform = page.initial_transform(true).to_kurbo();
        let mut ctx = Context::new(transform, Rect::new(0.0, 0.0, w as f64, h as f64), &cache, page.xref(), InterpreterSettings::default());
        let mut dev = TextDevice { chars: Vec::new(), rects: Vec::new(), last: None };
        interpret_page(page, &mut ctx, &mut dev);
        out.push(PageText::finish(dev.chars, dev.rects));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PDF d'une page avec deux lignes de texte en Helvetica (police standard, non incorporée), xref calculée.
    fn mini_pdf() -> Vec<u8> {
        let content = "BT /F1 24 Tf 100 700 Td (Design Patterns) Tj ET\nBT /F1 24 Tf 100 600 Td (Cours de G\\351nie) Tj ET\n";
        let objs = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
            format!("<< /Length {} >>\nstream\n{}endstream", content.len(), content),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_string(),
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offs = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offs.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{}\nendobj\n", i + 1, o).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
        for o in offs {
            pdf.extend(format!("{o:010} 00000 n \n").bytes());
        }
        pdf.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
        pdf
    }

    #[test]
    fn extraction_et_recherche() {
        let pages = extract(Arc::new(mini_pdf())).expect("extraction");
        assert_eq!(pages.len(), 1);
        let p = &pages[0];
        assert!(!p.is_empty());
        // « Design Patterns » (avec ou sans espace, casse libre) et accent plié : « Génie » trouvé par « genie ».
        assert_eq!(search(&pages, &normalize_query("design patterns")).len(), 1);
        assert_eq!(search(&pages, &normalize_query("DESIGNPATTERN")).len(), 1);
        assert_eq!(search(&pages, &normalize_query("genie")).len(), 1);
        assert!(search(&pages, &normalize_query("introuvable")).is_empty());
        // Le saut de ligne coupe : la fin de la 1re ligne et le début de la 2e ne forment pas un résultat.
        assert!(search(&pages, &normalize_query("patternscours")).is_empty());
        // Boîte plausible : dans la page, en haut pour la 1re ligne (y = 792 - 700 en points, origine en haut).
        let h = search(&pages, &normalize_query("design"))[0];
        let r = h.rect(&pages).unwrap();
        assert!(r[0] >= 90.0 && r[2] > r[0] && r[3] > r[1], "{r:?}");
        assert!(r[1] > 60.0 && r[3] < 130.0, "{r:?}");
    }

    #[test]
    fn normalisation() {
        assert_eq!(normalize_query("Éléphant  ﬁn"), "elephantfin".chars().collect::<Vec<_>>());
        assert!(normalize_query(" \n ").is_empty());
    }
}
