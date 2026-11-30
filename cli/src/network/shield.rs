//! Bloqueio de anúncios e rastreadores, no modelo do Apollo original: dois
//! motores independentes (EasyList e EasyPrivacy), consultados antes de cada
//! sub-recurso. A navegação principal nunca passa por eles, porque foi pedida
//! pelo usuário. Só as regras de rede são carregadas: sem JavaScript na Web
//! pública, filtros cosméticos e scriptlets não teriam efeito.

use adblock::{Engine, request::Request};
use apollo_engine::layout::assets::ResourceKind;
use reqwest::Url;
use std::path::PathBuf;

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
    pub fn add(&mut self, category: Category) {
        match category {
            Category::Ads => self.ads += 1,
            Category::Trackers => self.trackers += 1,
        }
    }
}

pub struct Shield {
    engines: [Engine; 2],
}

impl Shield {
    /// Usa as listas baixadas por `apollo update-filters` quando forem válidas
    /// para esta versão do motor; senão, as embutidas no executável.
    pub fn load() -> Self {
        let engines = [0, 1].map(|index| {
            let mut engine = Engine::default();
            let updated = filters_dir()
                .and_then(|dir| std::fs::read(dir.join(format!("{}.dat", NAMES[index]))).ok())
                .is_some_and(|bytes| engine.deserialize(&bytes).is_ok());
            if !updated {
                engine
                    .deserialize(EMBEDDED[index])
                    .expect("embedded filter engine");
            }
            engine
        });
        Self { engines }
    }

    #[cfg(test)]
    pub fn from_rules(ads: &str, trackers: &str) -> Self {
        Self {
            engines: [ads, trackers].map(|rules| Engine::new_with_list_text(rules.to_owned())),
        }
    }

    pub fn check(&self, url: &Url, source: &Url, kind: ResourceKind) -> Option<Category> {
        let request =
            Request::new(url.as_str(), source.as_str(), request_type(kind), "GET").ok()?;
        [Category::Ads, Category::Trackers]
            .into_iter()
            .zip(&self.engines)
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
        for engine in &self.engines {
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

/// Baixa EasyList e EasyPrivacy e grava os motores compilados no perfil.
/// Só roda quando o usuário pede: o navegador não faz conexões espontâneas.
pub fn update() -> Result<String, String> {
    use adblock::lists::{FilterSet, ParseOptions, RuleTypes};
    use std::io::Read;
    let dir = filters_dir().ok_or("Defina HOME ou XDG_DATA_HOME.")?;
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
    std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
    for (name, bytes) in compiled {
        let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(|error| error.to_string())?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|error| error.to_string())?;
        file.persist(dir.join(format!("{name}.dat")))
            .map_err(|error| error.to_string())?;
    }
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
