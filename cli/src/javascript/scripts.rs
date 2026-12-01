//! The page's own scripts, in the order a browser runs them: parser-blocking
//! scripts first, then `defer` scripts, then `async` ones.

use super::document::attr;
use crate::subresources::{Fetched, MAX_SCRIPT, SCRIPT_BUDGET};
use apollo_engine::{
    Node,
    layout::assets::{ResourceKind, script_type},
};
use reqwest::Url;
use rquickjs::{
    Ctx, Error, Module, Runtime,
    loader::{ImportAttributes, Loader, Resolver},
};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_SCRIPTS: usize = 256;
const MAX_INLINE: usize = 2 * 1024 * 1024;

pub(super) struct Scripts {
    pub classic: Vec<Classic>,
    pub modules: Vec<ModuleRoot>,
    base: Option<Url>,
    sources: Rc<HashMap<String, String>>,
}

pub(super) struct Classic {
    /// Position of the `<script>` among the document's elements.
    pub element: usize,
    pub name: String,
    pub source: String,
}

pub(super) enum ModuleRoot {
    Inline(String, String),
    External(String),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Timing {
    Blocking,
    Defer,
    Async,
}

/// Parses the document address scripts resolve against: HTTP or HTTPS.
pub(super) fn base_url(base: &str) -> Result<Url, String> {
    let url = Url::parse(base).map_err(|error| error.to_string())?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err("Base de scripts inválida.".into());
    }
    Ok(url)
}

impl Scripts {
    pub fn collect(
        nodes: &[Node],
        base: Option<&str>,
        fetched: &[Fetched],
    ) -> Result<Self, String> {
        let base = base.map(base_url).transpose()?;
        let mut bytes = 0;
        let mut sources = HashMap::new();
        for item in fetched
            .iter()
            .filter(|item| item.resource.kind == ResourceKind::Script)
        {
            bytes += item.body.len();
            if bytes > SCRIPT_BUDGET || item.body.len() > MAX_SCRIPT {
                return Err("Scripts externos acima do limite.".into());
            }
            if let Some(url) = base
                .as_ref()
                .and_then(|base| resolve(base, &item.resource.href))
                && let Ok(value) = std::str::from_utf8(&item.body)
            {
                sources.insert(url.to_string(), value.to_owned());
            }
        }
        let mut result = Self {
            classic: Vec::new(),
            modules: Vec::new(),
            base,
            sources: Rc::new(sources),
        };
        let mut classic = Vec::new();
        result.visit(nodes, false, &mut 0, &mut 0, &mut 0, &mut classic)?;
        // A stable sort keeps document order inside each group.
        classic.sort_by_key(|(timing, _)| *timing);
        result.classic = classic.into_iter().map(|(_, script)| script).collect();
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        &mut self,
        nodes: &[Node],
        inert: bool,
        elements: &mut usize,
        count: &mut usize,
        inline_bytes: &mut usize,
        classic: &mut Vec<(Timing, Classic)>,
    ) -> Result<(), String> {
        for node in nodes {
            let Node::Element {
                name,
                attrs,
                children,
            } = node
            else {
                continue;
            };
            let element = *elements;
            *elements += 1;
            if name != "script" || inert {
                // Template contents are counted but never run.
                let inert = inert || name == "template";
                self.visit(children, inert, elements, count, inline_bytes, classic)?;
                continue;
            }
            let Some(module) = script_type(attrs) else {
                continue;
            };
            if attr(attrs, "nomodule").is_some() {
                continue;
            }
            *count += 1;
            if *count > MAX_SCRIPTS {
                return Err("Quantidade de scripts acima do limite.".into());
            }
            let timing = if attr(attrs, "async").is_some() {
                Timing::Async
            } else if attr(attrs, "defer").is_some() {
                Timing::Defer
            } else {
                Timing::Blocking
            };
            if let Some(href) = attr(attrs, "src") {
                let Some(url) = self.base.as_ref().and_then(|base| resolve(base, href)) else {
                    continue;
                };
                if let Some(source) = self.sources.get(url.as_str()) {
                    if module {
                        self.modules.push(ModuleRoot::External(url.to_string()));
                    } else {
                        classic.push((
                            timing,
                            Classic {
                                element,
                                name: url.to_string(),
                                source: source.clone(),
                            },
                        ));
                    }
                }
                continue;
            }
            let source: String = children
                .iter()
                .filter_map(|node| match node {
                    Node::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            *inline_bytes += source.len();
            if *inline_bytes > MAX_INLINE {
                return Err("Scripts inline acima do limite.".into());
            }
            if module {
                if let Some(base) = &self.base {
                    self.modules.push(ModuleRoot::Inline(
                        format!("{base}#apollo-inline-{count}"),
                        source,
                    ));
                }
            } else {
                // Inline scripts ignore `async` and `defer`.
                classic.push((
                    Timing::Blocking,
                    Classic {
                        element,
                        name: format!("inline-{count}"),
                        source,
                    },
                ));
            }
        }
        Ok(())
    }

    pub fn install(&self, runtime: &Runtime, missing: Option<Rc<RefCell<BTreeSet<String>>>>) {
        if let Some(base) = &self.base {
            runtime.set_loader(
                PageModules(base.clone()),
                MemoryLoader {
                    sources: self.sources.clone(),
                    missing,
                },
            );
        }
    }

    pub fn missing(&self) -> Result<Vec<String>, String> {
        if self.modules.is_empty() {
            return Ok(Vec::new());
        }
        let runtime = Runtime::new().map_err(|error| error.to_string())?;
        runtime.set_memory_limit(64 * 1024 * 1024);
        runtime.set_max_stack_size(1024 * 1024);
        let deadline = Instant::now() + Duration::from_millis(500);
        runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
        let missing = Rc::new(RefCell::new(BTreeSet::new()));
        self.install(&runtime, Some(missing.clone()));
        let context = rquickjs::Context::full(&runtime).map_err(|error| error.to_string())?;
        context.with(|ctx| {
            for root in &self.modules {
                let (name, source) = match root {
                    ModuleRoot::Inline(name, source) => (name, source),
                    ModuleRoot::External(name) => (name, &self.sources[name]),
                };
                if Module::declare(ctx.clone(), name.as_str(), source.as_str()).is_err() {
                    let _ = ctx.catch();
                }
            }
        });
        Ok(std::mem::take(&mut *missing.borrow_mut())
            .into_iter()
            .collect())
    }
}

fn resolve(base: &Url, href: &str) -> Option<Url> {
    if href.trim().is_empty() {
        return None;
    }
    let url = base.join(href.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// `import.meta.url`: the module's address, or the page's for inline
/// modules, which webpack bundles use to locate their assets.
pub(super) fn set_import_meta<T>(module: &Module<'_, T>, name: &str) {
    let url = name
        .split_once("#apollo-inline-")
        .map_or(name, |(page, _)| page);
    if let Ok(meta) = module.meta() {
        let _ = meta.set("url", url);
    }
}

struct PageModules(Url);

impl Resolver for PageModules {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        base: &str,
        name: &str,
        attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if attributes.is_some()
            || !(name.starts_with('/')
                || name.starts_with("./")
                || name.starts_with("../")
                || name.starts_with("http://")
                || name.starts_with("https://"))
        {
            return Err(Error::new_resolving(base, name));
        }
        // Any HTTP(S) address: the loader only has the sources the browser
        // process fetched, under its subresource rules and the shield.
        let context = Url::parse(base).unwrap_or_else(|_| self.0.clone());
        let url = resolve(&context, name).ok_or_else(|| Error::new_resolving(base, name))?;
        Ok(url.to_string())
    }
}

struct MemoryLoader {
    sources: Rc<HashMap<String, String>>,
    missing: Option<Rc<RefCell<BTreeSet<String>>>>,
}

impl Loader for MemoryLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js>> {
        if let Some(source) = self.sources.get(name) {
            let module = Module::declare(ctx.clone(), name, source.as_str())?;
            set_import_meta(&module, name);
            Ok(module)
        } else {
            if let Some(missing) = &self.missing {
                let mut missing = missing.borrow_mut();
                if missing.len() < apollo_engine::layout::assets::MAX_RESOURCES {
                    missing.insert(name.to_owned());
                }
            }
            Err(Error::new_loading(name))
        }
    }
}
