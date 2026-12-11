//! Versiones y lectura de la respuesta de GitHub Releases (sin depender de Android, para poder probarlo).

use serde::Deserialize;

/// Versión de esta compilación (la misma que `versionName` del APK).
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Repositorio público de donde salen las actualizaciones.
pub const REPO: &str = "soscura27-lgtm/C-mara-";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// Acepta "1.2.3", "v1.2.3", "V1.2", "1.2.3-beta" (lo que sigue al guion se ignora).
    pub fn parse(text: &str) -> Option<Version> {
        let t = text.trim().trim_start_matches(['v', 'V']);
        let core = t.split(['-', '+', ' ']).next()?;
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().map(|p| p.parse().ok()).unwrap_or(Some(0))?;
        let patch = parts.next().map(|p| p.parse().ok()).unwrap_or(Some(0))?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version { major, minor, patch })
    }

    pub fn current() -> Version {
        Version::parse(CURRENT).unwrap_or(Version { major: 0, minor: 0, patch: 0 })
    }

    /// Código de versión de Android: 1.2.3 -> 10203.
    pub fn code(self) -> u32 {
        self.major * 10_000 + self.minor * 100 + self.patch
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Lo que nos interesa de una release.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub title: String,
    pub notes: String,
    pub apk_url: String,
    pub apk_name: String,
    pub apk_size: u64,
    pub page_url: String,
    pub published: String,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

/// Lee la respuesta de `GET /repos/{repo}/releases/latest`.
pub fn parse_latest_release(json: &str) -> Result<Release, String> {
    let r: GhRelease =
        serde_json::from_str(json).map_err(|e| format!("Respuesta inesperada de GitHub: {e}"))?;
    if r.draft || r.prerelease {
        return Err("La última versión todavía no es pública.".into());
    }
    let version = Version::parse(&r.tag_name)
        .ok_or_else(|| format!("La etiqueta \"{}\" no es una versión.", r.tag_name))?;
    let apk = r
        .assets
        .iter()
        .filter(|a| a.name.to_ascii_lowercase().ends_with(".apk"))
        .max_by_key(|a| a.size)
        .ok_or_else(|| "La versión publicada no trae APK.".to_string())?;
    Ok(Release {
        version,
        title: r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| r.tag_name.clone()),
        notes: r.body.unwrap_or_default().replace("\r\n", "\n").trim().to_string(),
        apk_url: apk.browser_download_url.clone(),
        apk_name: apk.name.clone(),
        apk_size: apk.size,
        page_url: r.html_url,
        published: r
            .published_at
            .map(|p| p.chars().take(10).collect())
            .unwrap_or_default(),
    })
}

/// Mensaje de error amable a partir del código HTTP.
pub fn http_error_message(code: i32) -> String {
    match code {
        404 => "Todavía no hay versiones publicadas.".into(),
        403 | 429 => "GitHub limitó las consultas; intenta más tarde.".into(),
        500..=599 => "GitHub no responde en este momento.".into(),
        c => format!("Error al consultar GitHub (HTTP {c})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_versions() {
        assert_eq!(Version::parse("v1.2.3"), Some(Version { major: 1, minor: 2, patch: 3 }));
        assert_eq!(Version::parse("2.0"), Some(Version { major: 2, minor: 0, patch: 0 }));
        assert_eq!(Version::parse("1.4.0-beta"), Some(Version { major: 1, minor: 4, patch: 0 }));
        assert_eq!(Version::parse("hola"), None);
        assert_eq!(Version::parse("1.2.3.4"), None);
        assert!(Version::parse("1.10.0").unwrap() > Version::parse("1.9.9").unwrap());
        assert_eq!(Version::parse("1.2.3").unwrap().code(), 10203);
        assert!(Version::parse(CURRENT).is_some());
    }

    #[test]
    fn parse_release_json() {
        let json = r#"{
            "tag_name": "v1.1.0", "name": "Lente 1.1.0", "body": "- Mejor luna\r\n- Arreglos",
            "html_url": "https://github.com/x/y/releases/tag/v1.1.0",
            "published_at": "2026-12-11T03:00:00Z", "draft": false, "prerelease": false,
            "assets": [
              {"name": "notas.txt", "browser_download_url": "https://a/notas.txt", "size": 10},
              {"name": "Lente-1.1.0.apk", "browser_download_url": "https://a/Lente-1.1.0.apk", "size": 4200000}
            ]}"#;
        let r = parse_latest_release(json).unwrap();
        assert_eq!(r.version, Version { major: 1, minor: 1, patch: 0 });
        assert_eq!(r.apk_url, "https://a/Lente-1.1.0.apk");
        assert_eq!(r.notes, "- Mejor luna\n- Arreglos");
        assert_eq!(r.published, "2026-12-11");
        assert!(parse_latest_release(r#"{"tag_name":"v2","assets":[]}"#).is_err());
        assert!(parse_latest_release("no json").is_err());
    }
}
