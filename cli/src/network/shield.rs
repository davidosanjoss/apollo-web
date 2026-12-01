//! Bloqueio de anúncios e rastreadores, no modelo do Apollo original: dois
//! motores independentes (EasyList e EasyPrivacy), consultados antes de cada
//! sub-recurso. A navegação principal nunca passa por eles, porque foi pedida
//! pelo usuário. Regras de rede e de ocultação de elementos são carregadas;
//! scriptlets ficam de fora porque a Web pública roda sem JavaScript.

use adblock::{Engine, request::Request};
use apollo_engine::layout::assets::ResourceKind;
use reqwest::Url;
use std::{
    path::{Path, PathBuf},
    sync::RwLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// When the bundled lists were published, read from their header at build time.
const EMBEDDED_UPDATED: &str = env!("APOLLO_FILTERS_UPDATED");
/// Lists older than this trigger the update reminder.
pub const STALE_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// "Ignore" silences the reminder for this long.
pub const SNOOZE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

const EMBEDDED: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/ads.dat")),
    include_bytes!(concat!(env!("OUT_DIR"), "/tracking.dat")),
];
const NAMES: [&str; 2] = ["ads", "tracking"];
const SOURCES: [&str; 2] = [
    "https://easylist.to/easylist/easylist.txt",
    "https://easylist.to/easylist/easyprivacy.txt",
];
const MAX_LIST: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Ads,
    Trackers,
}

/// Contagem de sub-recursos bloqueados em uma página.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Blocked {
    pub ads: u32,
    pub trackers: u32,
}

impl Blocked {
    pub fn merge(&mut self, other: Blocked) {
        self.ads += other.ads;
        self.trackers += other.trackers;
    }

    pub fn add(&mut self, category: Category) {
        match category {
            Category::Ads => self.ads += 1,
            Category::Trackers => self.trackers += 1,
        }
    }
}

/// Persisted in the profile next to the downloaded lists.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct State {
    /// Seconds since the epoch of the last successful update.
    #[serde(default)]
    updated: u64,
    #[serde(default)]
    snoozed_until: u64,
}

pub struct Shield {
    engines: RwLock<[Engine; 2]>,
    /// Seconds since the epoch when the lists in use were published or fetched.
    updated: RwLock<u64>,
    directory: Option<PathBuf>,
}

impl Shield {
    /// Usa as listas baixadas pelo usuário quando forem válidas para esta
    /// versão do motor; senão, as embutidas no executável.
    pub fn load() -> Self {
        Self::load_from(filters_dir())
    }

    fn load_from(directory: Option<PathBuf>) -> Self {
        let (engines, updated) = engines(directory.as_deref());
        Self {
            engines: RwLock::new(engines),
            updated: RwLock::new(updated),
            directory,
        }
    }

    #[cfg(test)]
    pub fn from_rules(ads: &str, trackers: &str) -> Self {
        Self {
            engines: RwLock::new(
                [ads, trackers].map(|rules| Engine::new_with_list_text(rules.to_owned())),
            ),
            updated: RwLock::new(0),
            directory: None,
        }
    }

    /// Downloads the lists, stores them in the profile and starts using them.
    pub fn update(&self) -> Result<String, String> {
        let directory = self
            .directory
            .as_deref()
            .ok_or("Defina HOME ou XDG_DATA_HOME.")?;
        let report = download(directory)?;
        let (engines, updated) = engines(Some(directory));
        *self.engines.write().map_err(|error| error.to_string())? = engines;
        *self.updated.write().map_err(|error| error.to_string())? = updated;
        Ok(report)
    }

    /// Days since the lists in use were published or downloaded.
    pub fn age_days(&self, now: SystemTime) -> u64 {
        let updated = self.updated.read().map_or(0, |updated| *updated);
        seconds(now).saturating_sub(updated) / 86_400
    }

    /// Whether to show the reminder: the lists are stale and the user has not
    /// asked to ignore it recently.
    pub fn needs_reminder(&self, now: SystemTime) -> bool {
        self.age_days(now) >= STALE_AFTER.as_secs() / 86_400
            && read_state(self.directory.as_deref()).snoozed_until <= seconds(now)
    }

    /// Silences the reminder until `SNOOZE` has passed.
    pub fn snooze(&self, now: SystemTime) -> Result<(), String> {
        let directory = self.directory.as_deref().ok_or("Perfil indisponível.")?;
        let mut state = read_state(Some(directory));
        state.snoozed_until = seconds(now) + SNOOZE.as_secs();
        write_state(directory, state)
    }

    pub fn check(&self, url: &Url, source: &Url, kind: ResourceKind) -> Option<Category> {
        self.check_type(url, source, request_type(kind))
    }

    /// Checks a request by its type in the lists' terms, such as
    /// `xmlhttprequest` for `fetch` from scripts.
    pub fn check_type(&self, url: &Url, source: &Url, request_type: &str) -> Option<Category> {
        let request = Request::new(url.as_str(), source.as_str(), request_type, "GET").ok()?;
        let engines = self.engines.read().ok()?;
        [Category::Ads, Category::Trackers]
            .into_iter()
            .zip(engines.iter())
            .find_map(|(category, engine)| {
                engine
                    .check_network_request(&request)
                    .should_block()
                    .then_some(category)
            })
    }
}

impl Shield {
    /// Selectors to hide on a page: rules for its host plus generic rules for
    /// the classes and ids it uses, unless the lists exempt the site.
    pub fn hidden(&self, url: &Url, classes: &[String], ids: &[String]) -> Vec<String> {
        let mut selectors = std::collections::BTreeSet::new();
        let Ok(engines) = self.engines.read() else {
            return Vec::new();
        };
        for engine in engines.iter() {
            let resources = engine.url_cosmetic_resources(url.as_str());
            if !resources.generichide {
                selectors.extend(engine.hidden_class_id_selectors(
                    classes,
                    ids,
                    &resources.exceptions,
                ));
            }
            selectors.extend(resources.hide_selectors);
        }
        selectors
            .into_iter()
            .filter(|selector| selector.len() <= 256)
            .take(apollo_engine::layout::assets::MAX_HIDDEN)
            .collect()
    }
}

/// Loads the downloaded lists when both are valid for this engine version,
/// otherwise the bundled ones, and returns when they were obtained.
fn engines(directory: Option<&Path>) -> ([Engine; 2], u64) {
    let downloaded = directory.and_then(|directory| {
        let mut engines = [Engine::default(), Engine::default()];
        for (engine, name) in engines.iter_mut().zip(NAMES) {
            let bytes = std::fs::read(directory.join(format!("{name}.dat"))).ok()?;
            engine.deserialize(&bytes).ok()?;
        }
        let updated = read_state(Some(directory)).updated;
        (updated > 0).then_some((engines, updated))
    });
    downloaded.unwrap_or_else(|| {
        let engines = [0, 1].map(|index| {
            let mut engine = Engine::default();
            engine
                .deserialize(EMBEDDED[index])
                .expect("embedded filter engine");
            engine
        });
        (engines, EMBEDDED_UPDATED.parse().unwrap_or(0))
    })
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn read_state(directory: Option<&Path>) -> State {
    directory
        .and_then(|directory| std::fs::read(directory.join("estado.json")).ok())
        .filter(|bytes| bytes.len() <= 4096)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_state(directory: &Path, state: State) -> Result<(), String> {
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
    serde_json::to_writer(&mut file, &state).map_err(|error| error.to_string())?;
    file.persist(directory.join("estado.json"))
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn request_type(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Css => "stylesheet",
        ResourceKind::Image => "image",
        ResourceKind::Script => "script",
    }
}

/// Requisições a outro domínio registrável seguem sem cookies.
pub fn third_party(url: &Url, source: &Url) -> bool {
    Request::new(url.as_str(), source.as_str(), "other", "GET")
        .map_or(true, |request| request.is_third_party)
}

/// Remove parâmetros de rastreio de um endereço de navegação.
pub fn clean_url(url: &mut Url) {
    const PARAMS: [&str; 38] = [
        "fbclid",
        "gclid",
        "gclsrc",
        "dclid",
        "gbraid",
        "wbraid",
        "msclkid",
        "yclid",
        "twclid",
        "ttclid",
        "li_fat_id",
        "igshid",
        "igsh",
        "mc_cid",
        "mc_eid",
        "_hsenc",
        "_hsmi",
        "__hssc",
        "__hstc",
        "__hsfp",
        "hsctatracking",
        "mkt_tok",
        "oly_anon_id",
        "oly_enc_id",
        "vero_id",
        "wickedid",
        "rb_clickid",
        "s_cid",
        "ef_id",
        "_openstat",
        "srsltid",
        "gad_source",
        "epik",
        "trk",
        "trkcampaign",
        "sc_cid",
        "ncid",
        "spm",
    ];
    const PREFIXES: [&str; 5] = ["utm_", "pk_", "mtm_", "hsa_", "matomo_"];
    if url.query().is_none() {
        return;
    }
    let tracking = |name: &str| {
        let name = name.to_ascii_lowercase();
        PARAMS.contains(&name.as_str()) || PREFIXES.iter().any(|prefix| name.starts_with(prefix))
    };
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    if !pairs.iter().any(|(name, _)| tracking(name)) {
        return;
    }
    let kept: Vec<_> = pairs
        .into_iter()
        .filter(|(name, _)| !tracking(name))
        .collect();
    if kept.is_empty() {
        url.set_query(None);
    } else {
        url.query_pairs_mut().clear().extend_pairs(kept);
    }
}

fn filters_dir() -> Option<PathBuf> {
    let root = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("HOME")?);
            home.is_absolute().then(|| home.join(".local/share"))
        })?;
    Some(root.join("apollo-web/filters"))
}

/// Baixa as listas para o perfil, pela linha de comando.
pub fn update() -> Result<String, String> {
    let dir = filters_dir().ok_or("Defina HOME ou XDG_DATA_HOME.")?;
    download(&dir)
}

/// Baixa EasyList e EasyPrivacy e grava os motores compilados no perfil.
/// Só roda quando o usuário pede: o navegador não faz conexões espontâneas.
fn download(dir: &Path) -> Result<String, String> {
    use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
    use std::io::Read;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .https_only(true)
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|error| error.to_string())?;
    let mut compiled = Vec::new();
    let mut report = Vec::new();
    for (name, source) in NAMES.into_iter().zip(SOURCES) {
        let response = client
            .get(source)
            .send()
            .and_then(|response| response.error_for_status())
            .map_err(|error| format!("{source}: {error}"))?;
        let mut text = String::new();
        response
            .take(MAX_LIST + 1)
            .read_to_string(&mut text)
            .map_err(|error| format!("{source}: {error}"))?;
        if text.len() as u64 > MAX_LIST || !text.starts_with("[Adblock Plus") {
            return Err(format!("{source}: lista inválida."));
        }
        let mut set = FilterSet::new(false);
        let added = set.add_filter_list(
            text,
            ParseOptions {
                rule_types: RuleTypes::All,
                ..Default::default()
            },
        );
        report.push(format!(
            "{name}: {}",
            added.metadata.title.as_deref().unwrap_or(source)
        ));
        compiled.push((name, Engine::new_with_filter_set(set).serialize()));
    }
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    for (name, bytes) in compiled {
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|error| error.to_string())?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|error| error.to_string())?;
        file.persist(dir.join(format!("{name}.dat")))
            .map_err(|error| error.to_string())?;
    }
    let mut state = read_state(Some(dir));
    state.updated = seconds(SystemTime::now());
    write_state(dir, state)?;
    Ok(format!(
        "Listas atualizadas em {}.\n{}",
        dir.display(),
        report.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_lists_block_known_ads_and_trackers_but_not_first_party_assets() {
        let shield = Shield::load();
        let page = Url::parse("https://oglobo.globo.com/").unwrap();
        let check = |url: &str, kind| shield.check(&Url::parse(url).unwrap(), &page, kind);
        assert_eq!(
            check(
                "https://www.google-analytics.com/collect?v=1",
                ResourceKind::Image
            ),
            Some(Category::Trackers)
        );
        assert_eq!(
            check(
                "https://securepubads.g.doubleclick.net/pagead/ads?x=1",
                ResourceKind::Image
            ),
            Some(Category::Ads)
        );
        assert_eq!(
            check(
                "https://s2-oglobo.glbimg.com/abc=/600x0/i.s3.glbimg.com/foto.jpg",
                ResourceKind::Image
            ),
            None
        );
    }

    #[test]
    fn separates_categories_and_detects_third_parties() {
        let shield = Shield::from_rules("||ads.example^", "||track.example^$image");
        let page = Url::parse("https://news.example/").unwrap();
        let url = |value| Url::parse(value).unwrap();
        assert_eq!(
            shield.check(
                &url("https://ads.example/b.png"),
                &page,
                ResourceKind::Image
            ),
            Some(Category::Ads)
        );
        assert_eq!(
            shield.check(&url("https://track.example/p"), &page, ResourceKind::Image),
            Some(Category::Trackers)
        );
        assert_eq!(
            shield.check(
                &url("https://track.example/s.css"),
                &page,
                ResourceKind::Css
            ),
            None
        );
        assert!(!third_party(&url("https://img.news.example/a.png"), &page));
        assert!(third_party(&url("https://cdn.other.example/a.png"), &page));
    }

    #[test]
    fn hides_generic_and_site_specific_ad_containers() {
        let shield = Shield::from_rules(
            "##.ad-slot\n###banner\nnews.example##.promo\nnews.example#@#.ad-slot",
            "",
        );
        let classes = ["ad-slot".to_owned(), "story".to_owned()];
        let ids = ["banner".to_owned()];
        let other = Url::parse("https://other.example/").unwrap();
        let mut hidden = shield.hidden(&other, &classes, &ids);
        hidden.sort();
        assert_eq!(hidden, ["#banner", ".ad-slot"]);
        let news = Url::parse("https://news.example/").unwrap();
        let mut hidden = shield.hidden(&news, &classes, &ids);
        hidden.sort();
        assert_eq!(hidden, ["#banner", ".promo"]);
    }

    #[test]
    fn reminder_waits_thirty_days_and_respects_the_snooze() {
        let profile = tempfile::tempdir().unwrap();
        let shield = Shield::load_from(Some(profile.path().to_owned()));
        let published = UNIX_EPOCH + Duration::from_secs(EMBEDDED_UPDATED.parse().unwrap());
        let day = Duration::from_secs(86_400);
        assert_eq!(shield.age_days(published + 29 * day), 29);
        assert!(!shield.needs_reminder(published + 29 * day));
        let stale = published + 31 * day;
        assert!(shield.needs_reminder(stale));
        shield.snooze(stale).unwrap();
        assert!(!shield.needs_reminder(stale + 13 * day));
        assert!(shield.needs_reminder(stale + 15 * day));
        // A corrupt download falls back to the bundled lists and their date.
        std::fs::write(profile.path().join("ads.dat"), b"broken").unwrap();
        let reloaded = Shield::load_from(Some(profile.path().to_owned()));
        assert_eq!(reloaded.age_days(stale), 31);
    }

    #[test]
    fn removes_only_tracking_parameters() {
        let mut url =
            Url::parse("https://site.example/a?id=7&utm_source=x&FBCLID=y&q=a+b").unwrap();
        clean_url(&mut url);
        assert_eq!(url.as_str(), "https://site.example/a?id=7&q=a+b");
        let mut url = Url::parse("https://site.example/?utm_medium=mail").unwrap();
        clean_url(&mut url);
        assert_eq!(url.as_str(), "https://site.example/");
        let mut url = Url::parse("https://site.example/?q=utm_x").unwrap();
        clean_url(&mut url);
        assert_eq!(url.as_str(), "https://site.example/?q=utm_x");
    }
}
