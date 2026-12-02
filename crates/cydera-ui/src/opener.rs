//! Ouverture d'un fichier local dans une autre appli, fournie par l'hôte. Android n'a pas de `xdg-open` :
//! l'hôte donne un `ACTION_VIEW` sur une URI `content://` (voir `DocProvider.java`). Sans fournisseur (PC),
//! l'appelant ouvre le fichier lui-même.
use std::path::Path;
use std::sync::OnceLock;

type Opener = Box<dyn Fn(&Path, &str) -> Result<(), String> + Send + Sync>;
static OPENER: OnceLock<Opener> = OnceLock::new();

/// L'hôte ouvre le fichier (chemin, type MIME) dans l'appli de l'utilisateur ; l'erreur est affichée telle quelle.
pub fn set_opener(f: impl Fn(&Path, &str) -> Result<(), String> + Send + Sync + 'static) {
    let _ = OPENER.set(Box::new(f));
}

/// `None` : pas de fournisseur (PC). `Some(r)` : fichier confié à l'hôte.
pub fn open(path: &Path) -> Option<Result<(), String>> {
    OPENER.get().map(|f| f(path, mime(path)))
}

/// Type MIME d'après l'extension (les types utiles pour des documents de cours).
pub fn mime(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("pdf") => "application/pdf",
        Some("ppt") => "application/vnd.ms-powerpoint",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("doc") => "application/msword",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xls") => "application/vnd.ms-excel",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("odt") => "application/vnd.oasis.opendocument.text",
        Some("odp") => "application/vnd.oasis.opendocument.presentation",
        Some("ods") => "application/vnd.oasis.opendocument.spreadsheet",
        Some("zip") => "application/zip",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("mp4") => "video/mp4",
        Some("mp3") => "audio/mpeg",
        Some("txt" | "md" | "py" | "java" | "c" | "h" | "rs" | "sql") => "text/plain",
        Some("html" | "htm") => "text/html",
        Some("csv") => "text/csv",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_mime() {
        assert_eq!(mime(Path::new("/x/Cours 1.PDF")), "application/pdf");
        assert_eq!(mime(Path::new("tp.java")), "text/plain");
        assert_eq!(mime(Path::new("sans-extension")), "application/octet-stream");
    }
}
