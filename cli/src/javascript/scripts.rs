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

const MAX_SCRIPTS: usize = 32;
const MAX_INLINE: usize = 64 * 1024;

pub(super) struct Scripts {
    pub classic: Vec<String>,
    pub modules: Vec<ModuleRoot>,
    base: Option<Url>,
    sources: Rc<HashMap<String, String>>,
}

pub(super) enum ModuleRoot {
    Inline(String, String),
    External(String),
}

impl Scripts {
    pub fn collect(
        nodes: &[Node],
        base: Option<&str>,
        fetched: &[Fetched],
    ) -> Result<Self, String> {
        let base = base
            .map(|base| crate::network::Mode::Loopback.parse(base))
            .transpose()?;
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
        result.visit(nodes, &mut 0, &mut 0)?;
        Ok(result)
    }

    fn visit(
        &mut self,
        nodes: &[Node],
        count: &mut usize,
        inline_bytes: &mut usize,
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
            if name == "template" {
                continue;
            }
            if name != "script" {
                self.visit(children, count, inline_bytes)?;
                continue;
            }
            let Some(module) = script_type(attrs) else {
                continue;
            };
            *count += 1;
            if *count > MAX_SCRIPTS {
                return Err("Quantidade de scripts acima do limite.".into());
            }
            if let Some(href) = attr(attrs, "src") {
                let Some(url) = self.base.as_ref().and_then(|base| resolve(base, href)) else {
                    continue;
                };
                if let Some(source) = self.sources.get(url.as_str()) {
                    if module {
                        self.modules.push(ModuleRoot::External(url.to_string()));
                    } else {
                        self.classic.push(source.clone());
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
                self.classic.push(source);
            }
        }
        Ok(())
    }

    pub fn install(&self, runtime: &Runtime, missing: Option<Rc<RefCell<BTreeSet<String>>>>) {
        if let Some(base) = &self.base {
            runtime.set_loader(
                SameOrigin(base.clone()),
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
        runtime.set_memory_limit(32 * 1024 * 1024);
        runtime.set_max_stack_size(512 * 1024);
        let deadline = Instant::now() + Duration::from_millis(100);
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
    crate::network::Mode::Loopback.resolve(base, href).ok()
}

struct SameOrigin(Url);

impl Resolver for SameOrigin {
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
        let context = Url::parse(base).unwrap_or_else(|_| self.0.clone());
        let url = resolve(&context, name)
            .filter(|url| url.origin() == self.0.origin())
            .ok_or_else(|| Error::new_resolving(base, name))?;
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
            Module::declare(ctx.clone(), name, source.as_str())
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
